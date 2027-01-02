use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::HashSet;

use craft_geom::Shape;
use vectorcraft_color::{BlendMode, GradientGeom, GradientKind};
use vectorcraft_doc::{SERIES_GRAYS, SeriesStrokeStyle, TextObject};
pub(super) use vectorcraft_doc::{default_gray, default_series_color};

use super::axis::radar_axis;
use super::generate::is_dark;
use super::labels::{Line, Role, kept_line_angle, kept_line_rows, label_para, label_size, label_style, line_slot, type_stretch};
use super::{
    Affine, Arc, CharStyle, Color, ColorMode, Document, GraphKind, GraphSpec, HashMap, Node, NodeId, NodeKind, Paint, Rect, Result, default_black,
    default_white, refresh_bounds,
};

// ---------- generation ----------

pub(super) fn default_series_paint(i: usize, mode: ColorMode) -> Paint {
    Paint::solid(default_series_color(i, mode))
}

/// Fill and stroke for one generated mark of series `i`. A stored fill is used only where the
/// generator paints with the series colour (`series_fill`). A stored stroke replaces that part's
/// own stroke, so a column's stroke stays a stroke and a line's markers do not repaint its line. The
/// series colour of a series without a stored fill is `mode`'s ([`default_series_color`]).
pub(super) fn series_marks(g: &GraphSpec, i: usize, series_fill: bool, stroke: Paint, width: f64, mode: ColorMode) -> (Paint, Paint, f64) {
    let slot = g.series_paints.get(i);
    let fill = if series_fill { slot.and_then(|p| p.fill.clone()).unwrap_or_else(|| default_series_paint(i, mode)) } else { Paint::None };
    let stroke = slot.and_then(|p| p.stroke.clone()).unwrap_or(stroke);
    let width = if slot.is_some_and(|p| p.stroke.is_some()) { slot.and_then(|p| p.stroke_width).unwrap_or(width) } else { width };
    (fill, stroke, width)
}

/// The caps, joins, miter limit and dashes series `i` keeps with its stroke, as its marks are drawn with them
/// ([`vectorcraft_doc::SeriesPaint::stroke_style`]). `None` when it keeps no stroke or only the default ones.
pub(super) fn series_stroke_style(g: &GraphSpec, i: usize) -> Option<&SeriesStrokeStyle> {
    g.series_paints.get(i).filter(|p| p.stroke.is_some())?.stroke_style.as_ref()
}

/// Give the stroke of `n`, a path drawn for a series, the series' kept `style`. Other art, such as a graph design, keeps
/// its own strokes.
pub(super) fn style_series_path(style: &SeriesStrokeStyle, n: &mut Arc<Node>) {
    if !matches!(n.kind, NodeKind::Path { .. }) || n.appearance.stroke().is_none() {
        return;
    }
    if let Some(st) = Arc::make_mut(n).appearance.stroke_mut() {
        style.apply(st);
    }
}

/// The paths directly inside series `i`'s group (`items`) with the series' kept fill and stroke opacity and blend mode on
/// their topmost fill and stroke, and its kept object opacity and blend mode. Other art, such as a graph design, keeps its
/// own. An opacity read from a file is held to 0..1, and one that is not a number is left out.
pub(super) fn with_series_opacity(g: &GraphSpec, i: usize, mut items: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let Some(slot) = g.series_paints.get(i) else { return items };
    let kept = |o: Option<f32>| o.filter(|o| o.is_finite()).map(|o| o.clamp(0.0, 1.0));
    let (fill, stroke, object) = (kept(slot.fill_opacity), kept(slot.stroke_opacity), kept(slot.opacity));
    if fill.is_none() && stroke.is_none() && object.is_none() && slot.fill_blend.is_none() && slot.stroke_blend.is_none() && slot.blend.is_none() {
        return items;
    }
    for item in &mut items {
        if !matches!(item.kind, NodeKind::Path { .. }) {
            continue;
        }
        let n = Arc::make_mut(item);
        if let Some(o) = object {
            n.opacity = o;
        }
        if let Some(b) = slot.blend {
            n.blend = b;
        }
        let ap = &mut n.appearance;
        if let Some(f) = ap.fill_mut() {
            if let Some(o) = fill {
                f.opacity = o;
            }
            if let Some(b) = slot.fill_blend {
                f.blend = b;
            }
        }
        if let Some(st) = ap.stroke_mut() {
            if let Some(o) = stroke {
                st.opacity = o;
            }
            if let Some(b) = slot.stroke_blend {
                st.blend = b;
            }
        }
    }
    items
}

/// The paths directly inside series `i`'s group (`items`) with the overprint the series keeps for its fill and stroke on
/// their topmost fill and stroke. Other art, such as a graph design, keeps its own.
pub(super) fn with_series_overprint(g: &GraphSpec, i: usize, mut items: Vec<Arc<Node>>, bands: &HashSet<NodeId>) -> Vec<Arc<Node>> {
    let Some(slot) = g.series_paints.get(i).filter(|slot| slot.fill_overprint || slot.stroke_overprint || slot.band_overprint == Some(true)) else {
        return items;
    };
    for item in items.iter_mut().filter(|item| matches!(item.kind, NodeKind::Path { .. })) {
        let stroke = slot.band_overprint.filter(|_| bands.contains(&item.id)).unwrap_or(slot.stroke_overprint);
        let ap = &mut Arc::make_mut(item).appearance;
        if let Some(f) = ap.fill_mut() {
            f.overprint = slot.fill_overprint;
        }
        if let Some(st) = ap.stroke_mut() {
            st.overprint = stroke;
        }
    }
    items
}

/// The fold angle an object's graph keeps for its series or line kind.
pub fn kept_graph_fold_angle(doc: &Document, id: NodeId, counts: &mut SeriesCounts) -> Option<f64> {
    if let Some((graph, line)) = graph_line(doc, id) {
        let spec = doc.node(graph)?.extras().graph.as_deref()?;
        return kept_line_angle(&spec.label_styles, line);
    }
    let r = series_group_or_mark(doc, id, counts).filter(|r| r.group != id)?;
    doc.node(r.graph)?.extras().graph.as_deref()?.series_paints.get(r.index)?.fold_angle
}

/// The paths directly inside series `i`'s group (`items`) with the fold angle the series keeps for them. Other art, such
/// as a graph design, has none.
pub(super) fn with_series_fold_angle(g: &GraphSpec, i: usize, mut items: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let Some(angle) = g.series_paints.get(i).and_then(|slot| slot.fold_angle) else { return items };
    for item in items.iter_mut().filter(|item| matches!(item.kind, NodeKind::Path { .. })) {
        crate::fold_angle::draw(Arc::make_mut(item), angle);
    }
    items
}

/// Keep `angle` (`None`: no angle, so each folds at its role's) for the series of each of `ids` that is a graph mark and
/// for the kind of each that is a graph line, so the graph gives it to them when it is drawn again. Called inside the
/// document edit that set the angle, so both undo together. Returns whether an angle a graph keeps changed.
pub fn capture_fold_angle(doc: &mut Document, ids: &[NodeId], angle: Option<f64>, counts: &mut SeriesCounts) -> bool {
    let (mut series, mut lines) = (HashSet::new(), HashSet::new());
    for id in ids {
        if let Some(line) = graph_line(doc, *id) {
            lines.insert(line);
        } else if let Some(r) = series_group_or_mark(doc, *id, counts).filter(|r| r.group != *id) {
            series.insert((r.graph, r.index));
        }
    }
    // Read first: taking a graph to change it copies what it keeps.
    let d: &Document = doc;
    let spec = |graph: NodeId| d.node(graph).and_then(|n| n.extras().graph.as_deref());
    lines.retain(|(graph, line)| spec(*graph).is_some_and(|g| kept_line_angle(&g.label_styles, *line) != angle));
    series.retain(|(graph, i)| spec(*graph).is_some_and(|g| g.series_paints.get(*i).and_then(|slot| slot.fold_angle) != angle));
    let changed = !lines.is_empty() || !series.is_empty();
    for (graph, line) in lines {
        let Some(g) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        match line {
            Line::Axis => g.label_styles.axis_fold_angle = angle,
            Line::Ring => g.label_styles.ring_fold_angle = angle,
        }
    }
    for (graph, index) in series {
        let Some(g) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        // `index` is below the graph's series count (`series_group_or_mark`).
        if g.series_paints.len() <= index {
            g.series_paints.resize(index + 1, vectorcraft_doc::SeriesPaint::default());
        }
        if let Some(slot) = g.series_paints.get_mut(index) {
            slot.fold_angle = angle;
        }
    }
    changed
}

/// Where a node inside a graph's generated series art belongs: the graph, the series group and
/// the series index stored on that group.
#[derive(Clone, Copy)]
pub struct SeriesRef {
    /// The graph.
    pub graph: NodeId,
    /// The series group in it.
    pub group: NodeId,
    /// The index of the series.
    pub index: usize,
}

/// Every node in a graph's series groups (the groups too), found in one pass over the document.
/// Axes, the legend and groups whose index is past the graph's series (the index comes from the
/// file) are left out.
pub fn series_members(doc: &Document) -> HashMap<NodeId, SeriesRef> {
    let mut out = HashMap::new();
    doc.walk(|n| {
        let Some(spec) = n.extras().graph.as_deref() else { return };
        let count = spec.series_count();
        for group in n.children().into_iter().flatten() {
            let Some(index) = group.extras().series_index.and_then(|i| usize::try_from(i).ok()).filter(|i| *i < count) else { continue };
            let r = SeriesRef { graph: n.id, group: group.id, index };
            group.walk(&mut |m| {
                out.insert(m.id, r);
            });
        }
    });
    out
}

/// The objects directly in a series group among `roots` and inside them, for an edit that reaches graph series marks
/// without naming them. They may include objects of groups that only look like series groups; the capture functions
/// check each one.
pub fn series_marks_in(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut out = Vec::new();
    for id in roots {
        if doc.parent_of(*id).and_then(|p| doc.node(p)).is_some_and(|g| g.extras().series_index.is_some()) {
            out.push(*id);
        }
        let Some(root) = doc.node(*id) else { continue };
        root.walk(&mut |n| {
            if n.extras().series_index.is_some() {
                out.extend(n.children().into_iter().flatten().map(|c| c.id));
            }
        });
    }
    out
}

/// Group Selection on a graph series targets its constituent marks and legend swatch, not a
/// group-level appearance which the generated art does not inherit. Other ids pass through.
/// The given order is kept, and expanded targets are deduplicated by first occurrence.
pub fn paint_targets(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let members = series_members(doc);
    if members.is_empty() {
        return ids.to_vec();
    }
    let mut out = Vec::new();
    for id in ids {
        // The series' own marks: the art of a graph design inside it keeps the design's paint (painting it would
        // last only until the graph is drawn again), so edit the design to change it.
        match members.get(id) {
            Some(r) if r.group == *id => {
                if let Some(group) = doc.node(*id) {
                    out.extend(group.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. })).map(|m| m.id));
                }
            }
            Some(r) if doc.parent_of(*id) != Some(r.group) || doc.node(*id).is_some_and(|n| !matches!(n.kind, NodeKind::Path { .. })) => {}
            _ => out.push(*id),
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|id| seen.insert(*id));
    out
}

/// `ids` with each graph series group replaced by the paths directly inside it, as [`paint_targets`] reads a series
/// group: the graph draws its series groups again with no rows of their own. A graph's Axes group is replaced by the
/// lines and labels directly inside it, and its Legend group by the labels directly inside it, which the graph keeps
/// rows for ([`capture_label_rows`]). A group with no such member, other ids and the art of a graph design pass
/// through, and the order of `ids` is kept.
pub fn series_group_marks(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    series_group_marks_where(doc, ids, |_| true)
}

/// The lines and labels directly in `n` when it is the Axes group of a graph, or the labels directly in it when it is
/// the graph's Legend group, in paint order. `None` for any other object.
pub fn graph_part_members(doc: &Document, n: &Node) -> Option<Vec<NodeId>> {
    if !matches!(n.kind, NodeKind::Group { .. }) || n.extras().series_index.is_some() {
        return None;
    }
    let axes = is_axes_group(n);
    if !axes && n.name.as_deref() != Some("Legend") {
        return None;
    }
    let spec = doc.parent_of(n.id).and_then(|parent| doc.node(parent)).and_then(|parent| parent.extras().graph.as_deref())?;
    let member = |c: &Node| matches!(c.kind, NodeKind::Text(_)) || (axes && line_in(spec, n, c).is_some());
    Some(n.children().into_iter().flatten().filter(|c| member(c)).map(|c| c.id).collect())
}

/// [`series_group_marks`] for the series groups, Axes groups and Legend groups `stands` accepts; the others pass
/// through.
pub fn series_group_marks_where(doc: &Document, ids: &[NodeId], stands: impl Fn(&Node) -> bool) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        match doc.node(*id) {
            Some(group) if is_series_group(doc, group) && stands(group) => {
                let marks: Vec<NodeId> =
                    group.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. })).map(|m| m.id).collect();
                if marks.is_empty() { out.push(*id) } else { out.extend(marks) }
            }
            Some(part) if stands(part) => match graph_part_members(doc, part) {
                Some(members) if !members.is_empty() => out.extend(members),
                _ => out.push(*id),
            },
            _ => out.push(*id),
        }
    }
    out.retain(|id| seen.insert(*id));
    out
}

/// Whether `n` is a graph series group: a child of a graph with one of the graph's series indexes ([`series_members`]).
/// It is looked up through its parent, with no pass over the document: the panels call this while they draw.
pub fn is_series_group(doc: &Document, n: &Node) -> bool {
    doc.is_graph_series_group(n)
}

/// Whether `id` is the art of a graph design drawn in a graph series (Object › Graph › Column or Marker): an object
/// inside a series group other than a path directly in it. The graph draws that art again from the design.
pub fn is_design_art(doc: &Document, id: NodeId) -> bool {
    doc.is_graph_design_art(id)
}

/// The paint of the topmost visible fill (`true`) or stroke (`false`) of `node`, and a stroke's weight (0 without paint).
/// With no such row: no paint.
pub fn shown_paint(node: &Node, fill: bool) -> (Paint, f64) {
    match node.appearance.items.iter().rev().find(|it| it.is_fill() == fill && it.visible()) {
        Some(vectorcraft_doc::AppearanceItem::Stroke(st)) if !st.paint.is_none() => (st.paint.clone(), st.width),
        Some(it) => (it.paint().clone(), 0.0),
        None => (Paint::None, 0.0),
    }
}

/// The caps, joins, miter limit and dashes of the topmost visible stroke of `node`, as a graph keeps them for a series:
/// `None` for the default ones, for a stroke without paint and without such a stroke.
pub fn shown_stroke_style(node: &Node) -> Option<SeriesStrokeStyle> {
    match node.appearance.items.iter().rev().find(|it| !it.is_fill() && it.visible()) {
        Some(vectorcraft_doc::AppearanceItem::Stroke(st)) if !st.paint.is_none() => SeriesStrokeStyle::of(st),
        _ => None,
    }
}

/// Copy the paint of the topmost visible fill (`true`) or stroke (`false`), and a stroke's weight, caps, joins, miter
/// limit and dashes, of generated series art just edited (`edited`: each object with the kind of row, later entries
/// replacing earlier ones) into that series' fill or stroke; art left without such a row keeps no paint. Gradients,
/// patterns and swatch links are kept as [`Paint`], not reduced to a solid color. The stroke of a Filled Lines band is
/// not stored, as bands keep their own outline; the one of a marker or legend swatch beside them is, and the bands keep
/// the fill they have ([`store_series_paints`]). An edit that leaves a gradient where it was (`before`: the document
/// before the edit) leaves the placement the series keeps ([`keep_unmoved_placement`]). Called inside the same document
/// edit, so both undo together. Returns whether a series' captured fill or stroke changed.
pub fn capture_series_top_paints(before: &Document, doc: &mut Document, edited: &[(NodeId, bool)]) -> bool {
    if edited.is_empty() {
        return false;
    }
    let members = series_members(doc);
    if members.is_empty() {
        return false;
    }
    let mut bands = SeriesBands::new();
    let mut captures = Vec::new();
    for (id, fill) in edited {
        // Only the paths the graph draws again, not the copy of a graph design.
        let Some(r) = members.get(id).filter(|r| doc.parent_of(*id) == Some(r.group)) else { continue };
        let Some(node) = doc.node(*id).filter(|n| matches!(n.kind, NodeKind::Path { .. })) else { continue };
        let mut beside_bands = false;
        if !*fill {
            let bands = bands.entry(r.group).or_insert_with(|| bands_in(doc, r.group));
            if bands.ids.contains(id) {
                continue;
            }
            beside_bands = bands.draws_bands;
        }
        let framed = along_axes(doc, r.graph, node);
        let (on_page, _) = shown_paint(node, *fill);
        let node: &Node = &framed;
        let (mut paint, width) = shown_paint(node, *fill);
        keep_fitted(&mut paint, &on_page, to_axes(doc, r.graph));
        keep_unmoved_placement(before, r, *id, *fill, &mut paint);
        let width = (!*fill).then_some(width);
        let style = if *fill { None } else { shown_stroke_style(node) };
        let row = node.appearance.items.iter().rev().find(|it| it.is_fill() == *fill && it.visible());
        let overprint = row.is_some_and(vectorcraft_doc::AppearanceItem::overprint);
        captures.push(Capture {
            graph: r.graph,
            index: r.index,
            fill: *fill,
            paint,
            overprint,
            width,
            style,
            from: paint_box(node, width),
            beside_bands,
        });
    }
    store_series_paints(doc, captures)
}

/// The transform from the page to graph `graph`'s own axes ([`super::edit::own_frame`]).
fn to_axes(doc: &Document, graph: NodeId) -> Affine {
    doc.node(graph).map_or(Affine::IDENTITY, super::edit::own_frame)
}

/// `node`, a mark of graph `graph`, along the graph's own axes. The graph draws its marks along them and then turns and
/// slants them with it, so a gradient is kept as it stands on the mark along those axes. One fitted to the mark is placed
/// there ([`keep_fitted`]).
fn along_axes<'a>(doc: &Document, graph: NodeId, node: &'a Node) -> Cow<'a, Node> {
    let to_frame = to_axes(doc, graph);
    if to_frame == Affine::IDENTITY {
        return Cow::Borrowed(node);
    }
    let mut n = node.clone();
    n.transform(to_frame, false);
    Cow::Owned(n)
}

/// Take back the placement [`along_axes`] gave `paint` when the mark shows it fitted to its box on the page (`on_page`),
/// so the series fits it to each mark's own box. `to_frame` ([`to_axes`]) turns its angle, so a linear one runs the same way
/// on the page when the graph is drawn again.
fn keep_fitted(paint: &mut Paint, on_page: &Paint, to_frame: Affine) {
    let (Paint::Gradient(paint), Paint::Gradient(on_page)) = (paint, on_page) else { return };
    // Freeform points of its own are positioned, and move with the mark.
    if on_page.geom.is_some() || on_page.has_freeform_points() || paint.geom.is_none() {
        return;
    }
    let kind = on_page.gradient.kind;
    let mut vector = GradientGeom::fit(kind, UNIT_BOX, on_page.angle);
    vector.transform(to_frame, kind);
    let angle = vector.angle_deg();
    paint.clone_from(on_page);
    if angle.is_finite() {
        paint.angle = angle;
    }
}

/// Give `paint`, what an edit left on the fill (`fill`) or stroke of mark `id` (along the graph's axes), the placement the
/// series kept before the edit, when the mark showed that placement and the edit did not move the gradient (`before`: the
/// document before the edit). Transforms of the graph since it was drawn, such as a shear and its inverse, can leave a
/// radial gradient the same ellipse with its vector along another direction, and one fitted to the mark placed there.
fn keep_unmoved_placement(before: &Document, r: &SeriesRef, id: NodeId, fill: bool, paint: &mut Paint) {
    let Paint::Gradient(now) = &*paint else { return };
    let (Some(geom), Some(mark)) = (now.geom, before.node(id)) else { return };
    let Some(spec) = before.node(r.graph).and_then(|n| n.extras().graph.as_deref()) else { return };
    let Some(slot) = spec.series_paints.get(r.index) else { return };
    let mark = along_axes(before, r.graph, mark);
    let (shown, width) = shown_paint(&mark, fill);
    let Paint::Gradient(was) = &shown else { return };
    if !was.geom.is_some_and(|was| same_placement(&was, &geom, false)) {
        return;
    }
    let on = paint_box(&mark, (!fill).then_some(width));
    if let Some(kept) = kept_on(slot, fill, on) {
        let fitted = fitted_on(&kept, on, true);
        // A freeform gradient kept without points got them where the mark was drawn. It takes them for its own only when
        // the edit changed the gradient, and not when it changed, say, the stroke's weight.
        let automatic =
            matches!(&kept, Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform && g.geom.is_none() && !g.has_freeform_points());
        if automatic && same_paint_placed(&shown, &fitted) && same_paint_placed(paint, &shown) {
            *paint = kept;
        } else {
            take_kept_placement(paint, &kept, &fitted, true);
        }
    }
}

/// The bands each series group holds and whether it draws bands on redraw.
pub type SeriesBands = HashMap<NodeId, Bands>;

/// The generated bands and whether the series draws bands on redraw.
#[derive(Default)]
pub struct Bands {
    ids: HashSet<NodeId>,
    draws_bands: bool,
}

/// The Filled Lines bands in graph series group `group` and whether redraw draws any. For untagged series, the graph
/// draws bands before markers and legend swatches, so the lowest candidate IDs identify the bands even after Arrange.
fn bands_in(doc: &Document, group: NodeId) -> Bands {
    let bands = || {
        let node = doc.node(group)?;
        let children = node.children()?;
        let mut tagged = children
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Path { .. }))
            .filter_map(|n| n.extras().filled_line.map(|is_band| (n.id, is_band)))
            .peekable();
        if tagged.peek().is_some() {
            let ids = tagged.filter_map(|(id, band)| band.then_some(id)).collect();
            return Some(Bands { ids, draws_bands: true });
        }
        let index = node.extras().series_index.and_then(|i| usize::try_from(i).ok())?;
        let g = doc.parent_of(group).and_then(|graph| doc.node(graph))?.extras().graph.as_deref()?;
        let count = lines_filled(g, index).into_iter().filter(|filled| *filled).count();
        if count == 0 {
            return Some(Bands::default());
        }
        let width = g.filled_line_width();
        let mut marks: Vec<NodeId> = children.iter().filter(|n| may_be_band(n, width)).map(|n| n.id).collect();
        marks.sort_unstable();
        Some(Bands { ids: marks.into_iter().take(count).collect(), draws_bands: true })
    };
    bands().unwrap_or_default()
}

/// Whether series mark `n` may be a Filled Lines band. A square qualifies when its side matches the band width.
fn may_be_band(n: &Node, width: f64) -> bool {
    let NodeKind::Path { path, .. } = &n.kind else { return false };
    if path.subpaths.is_empty() || path.subpaths.iter().any(|subpath| !subpath.closed) {
        return false;
    }
    let [subpath] = path.subpaths.as_slice() else { return true };
    if subpath.anchors.len() != 4 {
        return true;
    }
    let anchors = subpath.anchors.contiguous();
    let [a, b, c, d] = &*anchors else { return true };
    let side = a.p.distance(b.p);
    (side - width).abs() < 1e-6 || ![(b, c), (c, d), (d, a)].iter().all(|(from, to)| (from.p.distance(to.p) - side).abs() < 1e-6)
}

/// Which of the lines series `i` draws are Filled Lines bands, in drawing order; none while the graph fills no lines. A
/// line or scatter series (whose index counts pairs of columns) draws a line through each run of two or more values
/// between blank cells, and it is a band when two neighboring points of it are in different places. A radar series draws
/// one line around two or more categories, a band when a value is plotted away from the center.
fn lines_filled(g: &GraphSpec, i: usize) -> Vec<bool> {
    if !g.connect_points || !g.draws_filled_lines() {
        return Vec::new();
    }
    let cells = g.cells();
    let cell = |row: &[Option<f64>], s: usize| row.get(s).copied().flatten();
    let runs = |points: Vec<Option<(f64, f64)>>| {
        let lines = points.split(Option::is_none).filter(|run| run.len() > 1);
        lines.map(|run| run.windows(2).any(|w| matches!(w, [a, b] if a != b))).collect()
    };
    match g.series_kind(i) {
        GraphKind::Line => runs(cells.iter().enumerate().map(|(c, row)| Some((c as f64, cell(row, i)?))).collect()),
        GraphKind::Radar if cells.len() > 1 => {
            let (lo, hi, _) = radar_axis(g);
            vec![cells.iter().any(|row| (cell(row, i).unwrap_or(0.0) - lo) / (hi - lo) > 0.0)]
        }
        GraphKind::Scatter => {
            let s = i.saturating_mul(2);
            runs(cells.iter().map(|row| Some((cell(row, s)?, cell(row, s.saturating_add(1))?))).collect())
        }
        _ => Vec::new(),
    }
}

/// Each graph's stored series paints before an edit's first capture into it. A later capture can put back what an earlier
/// one changed, so an edit compares what it leaves with these ([`settle_series_paints`]).
type SeriesPaintsBefore = HashMap<NodeId, Vec<vectorcraft_doc::SeriesPaint>>;

/// What an edit gave the characters of graph label `id`, applied to a character style ([`capture_label_text`]).
pub type LabelTextChange<'a> = &'a dyn Fn(NodeId, &mut CharStyle);

/// Does any graph in `before` now store other series paints than it did before the edit's first capture? Slots the
/// captures added past the old end and left empty are removed again, so they do not count as a change.
fn settle_series_paints(doc: &mut Document, before: SeriesPaintsBefore) -> bool {
    let mut changed = false;
    for (graph, was) in before {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let empty = vectorcraft_doc::SeriesPaint::default();
        if spec.series_paints.get(was.len()..).is_some_and(|added| added.iter().all(|slot| *slot == empty)) {
            spec.series_paints.truncate(was.len());
        }
        changed |= spec.series_paints != was;
    }
    changed
}

/// The box a series keeps a gradient relative to: (0, 0)–(1, 1), as graphic styles keep theirs.
const UNIT_BOX: Rect = vectorcraft_doc::GraphicStyle::UNIT_BOX;

/// The gradient `slot` keeps for its fill (`fill`) or stroke as the graph draws it on box `on`: one kept relative to the
/// unit box placed on `on`, also when `on` has no width or no height, and one kept in document coordinates as it is kept.
/// None when the slot keeps no gradient, or keeps one relative to the unit box and there is no box.
fn kept_on(slot: &vectorcraft_doc::SeriesPaint, fill: bool, on: Option<Rect>) -> Option<Paint> {
    let (kept, unit) = if fill { (&slot.fill, slot.fill_unit_box) } else { (&slot.stroke, slot.stroke_unit_box) };
    let Some(Paint::Gradient(g)) = kept else { return None };
    if !unit {
        return Some(Paint::Gradient(g.clone()));
    }
    let on = on?;
    let mut g = g.clone();
    g.rebase(UNIT_BOX, on);
    Some(Paint::Gradient(g))
}

/// Whether `a` and `b` are the same paint, a gradient's vector, focal point and freeform points each within 1e-6 pt (the
/// rounding a move or a placement on another box leaves).
fn same_paint_placed(a: &Paint, b: &Paint) -> bool {
    let (Paint::Gradient(a), Paint::Gradient(b)) = (a, b) else { return a == b };
    let near = |p: craft_geom::Point, q: craft_geom::Point| (p - q).hypot() <= 1e-6;
    let mut a = (**a).clone();
    match (&mut a.geom, &b.geom) {
        (Some(ag), Some(bg)) => {
            let focal = match (ag.focal, bg.focal) {
                (Some(p), Some(q)) => near(p, q),
                (p, q) => p.is_none() && q.is_none(),
            };
            if !(near(ag.start, bg.start) && near(ag.end, bg.end) && focal) {
                return false;
            }
            (ag.start, ag.end, ag.focal) = (bg.start, bg.end, bg.focal);
        }
        (None, None) => {}
        _ => return false,
    }
    match (&mut a.freeform, &b.freeform) {
        (Some(af), Some(bf)) => {
            if af.points.len() != bf.points.len() || !af.points.iter().zip(&bf.points).all(|(p, q)| near(p.at, q.at)) {
                return false;
            }
            for (p, q) in af.points.iter_mut().zip(&bf.points) {
                p.at = q.at;
            }
        }
        (None, None) => {}
        _ => return false,
    }
    a == **b
}

/// Give `paint` the placement of the gradient `kept` (both on one box, along the graph's axes) when it shows it. The
/// drawing of a rotated graph and the way back to its axes leave the vector, its aspect and the focal point within 1e-6 pt.
/// With `by_ellipse`, a radial gradient shows it when it is the same ellipse, whatever direction its vector runs along.
/// `fitted` is `kept` as the graph draws it ([`fitted_on`]): a gradient that `kept` fits to each mark's box stays so.
fn take_kept_placement(paint: &mut Paint, kept: &Paint, fitted: &Paint, by_ellipse: bool) {
    let (Paint::Gradient(paint), Paint::Gradient(kept), Paint::Gradient(fitted)) = (paint, kept, fitted) else { return };
    if paint.gradient.kind != kept.gradient.kind {
        return;
    }
    let (Some(geom), Some(kept_geom)) = (&mut paint.geom, &fitted.geom) else { return };
    if same_placement(geom, kept_geom, by_ellipse && kept.gradient.kind == GradientKind::Radial) {
        *geom = *kept_geom;
        // A freeform gradient's points go with its placement.
        // One fitted to the box is drawn at its angle along the graph's axes, not at the vector's angle on the page.
        if kept.geom.is_none() && kept.gradient.kind != GradientKind::Freeform {
            (paint.geom, paint.angle) = (None, kept.angle);
        }
    }
}

/// Whether `a` and `b` place a gradient alike, each point within 1e-6 pt: the start, the focal point, and the end with the
/// extent across the vector, or with `by_ellipse` the ellipse they reach ([`same_ellipse`]).
fn same_placement(a: &GradientGeom, b: &GradientGeom, by_ellipse: bool) -> bool {
    let near = |p: craft_geom::Point, q: craft_geom::Point| (p - q).hypot() <= 1e-6;
    let across = |g: &GradientGeom| (g.end - g.start) * g.aspect;
    let same_extent = if by_ellipse {
        same_ellipse(a, b)
    } else {
        near(a.end, b.end) && (across(a) - across(b)).hypot() <= 1e-6 && a.aspect.is_sign_negative() == b.aspect.is_sign_negative()
    };
    same_extent && near(a.start, b.start) && near(a.focal_point(), b.focal_point())
}

/// `kept` as the graph draws it on box `on`: on a graph turned or slanted on the page (`framed`), a gradient fitted to the
/// box is placed there before it is drawn on the page.
fn fitted_on(kept: &Paint, on: Option<Rect>, framed: bool) -> Paint {
    let mut paint = kept.clone();
    if framed && let (Paint::Gradient(g), Some(on)) = (&mut paint, on) {
        g.pin(on);
    }
    paint
}

/// Whether two radial gradients reach as far in every direction, to about 1e-6 pt, whatever axis of that ellipse their
/// vectors run along.
fn same_ellipse(a: &GradientGeom, b: &GradientGeom) -> bool {
    // M·Mᵀ of the ellipse's two axes M: its squares and its product.
    let extent = |g: &GradientGeom| {
        let u = g.end - g.start;
        let w = craft_geom::Vec2::new(-u.y, u.x) * g.aspect;
        [u.x * u.x + w.x * w.x, u.y * u.y + w.y * w.y, u.x * u.y + w.x * w.y]
    };
    let (a, b) = (extent(a), extent(b));
    let size = (b[0] + b[1]).sqrt();
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= 1e-6 * size)
}

/// The box a gradient on `node`'s fill (`width` None) or on its stroke of `width` is placed on: the geometric bounds, grown
/// by half the weight for a stroke. The box can have no width or no height.
fn paint_box(node: &Node, width: Option<f64>) -> Option<Rect> {
    let b = node.geometric_bounds()?;
    Some(width.map_or(b, |w| vectorcraft_doc::appearance::stroke_paint_bounds(b, w)))
}

/// `paint` as a series keeps it: a gradient placed on `from` (the edited mark's [`paint_box`]) is moved to the same place
/// relative to [`UNIT_BOX`], so each mark takes it on its own box. A box with no width or no height, which a gradient's
/// place cannot be kept relative to, leaves the paint in document coordinates. Returns the paint and whether it was moved.
fn unit_box_paint(paint: Paint, from: Option<Rect>) -> (Paint, bool) {
    match (paint, from.filter(|b| b.width() > 1e-9 && b.height() > 1e-9)) {
        (Paint::Gradient(mut g), Some(from)) => {
            g.rebase(from, UNIT_BOX);
            (Paint::Gradient(g), true)
        }
        (paint, _) => (paint, false),
    }
}

/// The paths directly inside series `i`'s group (`items`) with the series' kept gradients, which are kept relative to the
/// unit box, placed on each path's own box: a fill on its geometric bounds, a stroke on its stroke's box. Paints kept in
/// document coordinates (from files saved before the unit box) are left as they are.
pub(super) fn with_series_gradients(g: &GraphSpec, i: usize, mut items: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let Some(slot) = g.series_paints.get(i) else { return items };
    fn kept(p: &Option<Paint>, unit: bool) -> Option<&Paint> {
        p.as_ref().filter(|p| unit && matches!(p, Paint::Gradient(_)))
    }
    let (fill, stroke) = (kept(&slot.fill, slot.fill_unit_box), kept(&slot.stroke, slot.stroke_unit_box));
    // A Filled Lines band takes the fill kept for the bands alone when no fill is kept, else the kept stroke.
    let band_fill = match (&slot.fill, &slot.band_fill) {
        (Some(_), _) => None,
        (None, Some(_)) => kept(&slot.band_fill, slot.band_unit_box),
        (None, None) => stroke,
    };
    if fill.is_none() && stroke.is_none() && band_fill.is_none() {
        return items;
    }
    let fill_from_store = |p: &Paint| fill == Some(p) || band_fill == Some(p);
    let stroke_from_store = |p: &Paint| stroke == Some(p);
    for item in &mut items {
        if !matches!(item.kind, NodeKind::Path { .. }) {
            continue;
        }
        let Some(b) = item.geometric_bounds() else { continue };
        let ap = &item.appearance;
        if !ap.fill().is_some_and(|f| fill_from_store(&f.paint)) && !ap.stroke().is_some_and(|st| stroke_from_store(&st.paint)) {
            continue;
        }
        let ap = &mut Arc::make_mut(item).appearance;
        if let Some(f) = ap.fill_mut().filter(|f| fill_from_store(&f.paint))
            && let Paint::Gradient(gp) = &mut f.paint
        {
            gp.rebase(UNIT_BOX, b);
        }
        if let Some(st) = ap.stroke_mut().filter(|st| stroke_from_store(&st.paint)) {
            let to = st.paint_bounds(b);
            if let Paint::Gradient(gp) = &mut st.paint {
                gp.rebase(UNIT_BOX, to);
            }
        }
    }
    items
}

/// A paint taken from a mark of series `index` of a graph: its fill's (`fill`), or its stroke's with the stroke's weight
/// and [`shown_stroke_style`].
struct Capture {
    graph: NodeId,
    index: usize,
    fill: bool,
    paint: Paint,
    /// Whether that fill or stroke overprints.
    overprint: bool,
    width: Option<f64>,
    style: Option<SeriesStrokeStyle>,
    /// The mark's [`paint_box`].
    from: Option<Rect>,
    /// The mark is a marker or legend swatch of a series that draws Filled Lines bands. Always false for a fill.
    beside_bands: bool,
}

/// Does `slot` keep a fill (`fill`) or stroke of None, set by a command, and not just the default of its graph type?
fn keeps_none(slot: &vectorcraft_doc::SeriesPaint, fill: bool) -> bool {
    let kept = if fill { &slot.fill } else { &slot.stroke };
    kept.as_ref().is_some_and(Paint::is_none)
}

/// Keep in `slot`, of series `index` in a document of color mode `mode`, the fill its Filled Lines bands are drawn with, so
/// a stroke stored for the markers and the legend swatch does not become the bands' fill.
fn keep_band_fill(slot: &mut vectorcraft_doc::SeriesPaint, index: usize, mode: ColorMode) {
    if slot.fill.is_some() || slot.band_fill.is_some() {
        return;
    }
    (slot.band_fill, slot.band_unit_box) = match &slot.stroke {
        Some(stroke) if !stroke.is_none() => (Some(stroke.clone()), slot.stroke_unit_box),
        _ => (Some(default_series_paint(index, mode)), false),
    };
}

/// Keep `on` as the stroke overprint of `slot`, taken from a mark beside Filled Lines bands. A change leaves the bands'
/// outline the overprint it had.
fn set_beside_overprint(slot: &mut vectorcraft_doc::SeriesPaint, on: bool) {
    if slot.stroke_overprint != on {
        slot.band_overprint = slot.band_overprint.or(Some(slot.stroke_overprint));
        slot.stroke_overprint = on;
    }
}

/// Store each capture in its series; a gradient is kept relative to the unit box ([`unit_box_paint`]). A stroke taken from
/// a mark beside Filled Lines bands leaves the bands their fill ([`keep_band_fill`]), and one without paint takes the kept
/// stroke away, so the series' line has its default stroke when the graph no longer fills lines. Returns whether a series'
/// captured fill or stroke differs from what the graph stored before the first capture.
fn store_series_paints(doc: &mut Document, captures: Vec<Capture>) -> bool {
    let mode = doc.color_mode;
    let mut before = SeriesPaintsBefore::new();
    for Capture { graph, index, fill, mut paint, overprint, width, style, from, beside_bands } in captures {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let framed = spec.shear != 0.0 || spec.angle != 0.0;
        let was = before.entry(graph).or_insert_with(|| spec.series_paints.clone());
        let was_none = was.get(index).is_some_and(|slot| keeps_none(slot, fill));
        // `index` is below the graph's series count (`series_members`).
        if spec.series_paints.len() <= index {
            spec.series_paints.resize(index + 1, vectorcraft_doc::SeriesPaint::default());
        }
        let Some(slot) = spec.series_paints.get_mut(index) else { continue };
        let line_overprint = slot.stroke_overprint;
        if beside_bands && paint.is_none() {
            if slot.stroke.as_ref().is_some_and(|stroke| !stroke.is_none()) {
                keep_band_fill(slot, index, mode);
                (slot.stroke, slot.stroke_unit_box, slot.stroke_width, slot.stroke_style) = (None, false, None, None);
                set_beside_overprint(slot, false);
            }
            continue;
        }
        // A mark that shows the kept gradient as it was drawn leaves the kept gradient as it is, and one whose gradient
        // changed only its colors leaves the kept placement as it is.
        let drawn = kept_on(slot, fill, from).is_some_and(|kept| {
            let fitted = fitted_on(&kept, from, framed);
            take_kept_placement(&mut paint, &kept, &fitted, false);
            same_paint_placed(&kept, &paint) || same_paint_placed(&fitted, &paint)
        });
        let (paint, unit) = unit_box_paint(paint, from);
        // A fill or stroke set to None takes its overprint with it, and the mark that gives the series its paint again
        // brings its own overprint along, in place of one set in between on a mark that still showed paint.
        let first_paint = was_none || keeps_none(slot, fill);
        let kept_overprint = if fill { &mut slot.fill_overprint } else { &mut slot.stroke_overprint };
        *kept_overprint = !paint.is_none() && if first_paint { overprint } else { *kept_overprint };
        if fill {
            // The bands take the kept fill too.
            (slot.band_fill, slot.band_unit_box) = (None, false);
            if !drawn {
                (slot.fill, slot.fill_unit_box) = (Some(paint), unit);
            }
        } else {
            // A stroke drawn on the marks replaces the empty one the series' line had.
            slot.no_line &= paint.is_none();
            if !drawn {
                if beside_bands {
                    if slot.stroke.as_ref() != Some(&paint) {
                        keep_band_fill(slot, index, mode);
                    }
                } else if slot.stroke.as_ref() != Some(&paint) {
                    // The stroke is the series' line's as well, whose paint a band takes.
                    (slot.band_fill, slot.band_unit_box) = (None, false);
                }
                (slot.stroke, slot.stroke_unit_box) = (Some(paint), unit);
            }
            (slot.stroke_width, slot.stroke_style) = (width, style);
            if beside_bands {
                let on = std::mem::replace(&mut slot.stroke_overprint, line_overprint);
                set_beside_overprint(slot, on);
            }
        }
    }
    settle_series_paints(doc, before)
}

/// Copy the opacity and blend mode of the topmost visible fill (`true`) or stroke (`false`) of generated series art just
/// edited (`edited`: each object with the kind of row) into that series' fill or stroke opacity and blend mode; art left
/// without a row of that kind keeps neither. Called inside the same document edit, so both undo together. Returns
/// whether a series' kept opacity or blend mode changed.
pub fn capture_series_opacity(doc: &mut Document, edited: &[(NodeId, bool)]) -> bool {
    store_series_rows(doc, edited, SeriesRow::Opacity)
}

/// Copy the overprint of the topmost visible fill (`true`) or stroke (`false`) of generated series art just edited
/// (`edited`: each object with the kind of row) into that series' fill or stroke overprint, as [`capture_series_opacity`]
/// copies its opacity. Rows without paint knock out. A stroke capture beside bands keeps their outline overprint apart
/// from the series' stroke overprint. Returns whether a series' kept overprint changed.
pub fn capture_series_overprint(doc: &mut Document, edited: &[(NodeId, bool)]) -> bool {
    store_series_rows(doc, edited, SeriesRow::Overprint)
}

#[derive(Clone, Copy)]
enum SeriesRow {
    Opacity,
    Overprint,
}

/// Store the requested properties of each edited mark's topmost visible fill (`true`) or stroke (`false`).
/// Later entries replace earlier ones. Returns whether what a series keeps changed.
fn store_series_rows(doc: &mut Document, edited: &[(NodeId, bool)], property: SeriesRow) -> bool {
    if edited.is_empty() {
        return false;
    }
    let members = series_members(doc);
    if members.is_empty() {
        return false;
    }
    let mut bands = SeriesBands::new();
    let captures: Vec<_> = edited
        .iter()
        .filter_map(|(id, fill)| {
            // Only the paths the graph draws again, not the copy of a graph design.
            let r = members.get(id).filter(|r| doc.parent_of(*id) == Some(r.group))?;
            let node = doc.node(*id).filter(|n| matches!(n.kind, NodeKind::Path { .. }))?;
            let row = node.appearance.items.iter().rev().find(|it| it.is_fill() == *fill && it.visible());
            let opacity = row.map(vectorcraft_doc::AppearanceItem::opacity).filter(|o| *o < 1.0);
            let blend = row.map(vectorcraft_doc::AppearanceItem::blend).filter(|b| *b != BlendMode::Normal);
            let overprint = row.is_some_and(|it| it.overprint() && !it.paint().is_none());
            let band = if matches!(property, SeriesRow::Overprint) && !*fill {
                let drawn = bands.entry(r.group).or_insert_with(|| bands_in(doc, r.group));
                drawn.draws_bands.then(|| drawn.ids.contains(id))
            } else {
                None
            };
            Some((r.graph, r.index, *fill, opacity, blend, overprint, band))
        })
        .collect();
    let mut before = SeriesPaintsBefore::new();
    for (graph, index, fill, opacity, blend, overprint, band) in captures {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let mut slot = spec.series_paints.get(index).cloned().unwrap_or_default();
        match property {
            SeriesRow::Opacity => {
                if fill {
                    (slot.fill_opacity, slot.fill_blend) = (opacity, blend);
                } else {
                    (slot.stroke_opacity, slot.stroke_blend) = (opacity, blend);
                }
            }
            SeriesRow::Overprint => {
                if fill {
                    slot.fill_overprint = overprint;
                } else if band == Some(true) && (slot.band_overprint.is_some() || slot.stroke.as_ref().is_some_and(|stroke| !stroke.is_none())) {
                    if slot.band_overprint.is_some() || slot.stroke_overprint != overprint {
                        slot.band_overprint = Some(overprint);
                    }
                } else if band == Some(false) {
                    set_beside_overprint(&mut slot, overprint);
                } else {
                    slot.stroke_overprint = overprint;
                }
            }
        }
        // A capture that matches the stored or default slot leaves the graph as it is.
        if spec.series_paints.get(index).map_or_else(|| slot == vectorcraft_doc::SeriesPaint::default(), |kept| *kept == slot) {
            continue;
        }
        before.entry(graph).or_insert_with(|| spec.series_paints.clone());
        // `index` is below the graph's series count (`series_members`).
        if spec.series_paints.len() <= index {
            spec.series_paints.resize(index + 1, vectorcraft_doc::SeriesPaint::default());
        }
        if let Some(kept) = spec.series_paints.get_mut(index) {
            *kept = slot;
        }
    }
    settle_series_paints(doc, before)
}

/// Copy the object transparency of generated series art just edited (`edited`) into what that series keeps: a path
/// directly in a series group sets the paths' object opacity and blend mode, and the series group itself sets the
/// group's opacity, blend mode, isolation, knockout and knockout shape. Called inside the same document edit, so both undo
/// together. Returns whether what a series keeps changed.
pub fn capture_series_object_opacity(doc: &mut Document, edited: &[NodeId]) -> bool {
    let mut before = SeriesPaintsBefore::new();
    for (graph, index, group, look) in object_opacity_captures(doc, edited) {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        // A fully opaque Normal object on a series the graph keeps nothing for leaves the graph as it is.
        if look == ObjectOpacity::default() && spec.series_paints.len() <= index {
            continue;
        }
        before.entry(graph).or_insert_with(|| spec.series_paints.clone());
        // `index` is below the graph's series count (`series_members`).
        if spec.series_paints.len() <= index {
            spec.series_paints.resize(index + 1, vectorcraft_doc::SeriesPaint::default());
        }
        let Some(slot) = spec.series_paints.get_mut(index) else { continue };
        if group {
            (slot.group_opacity, slot.group_blend) = (look.opacity, look.blend);
            (slot.group_isolate, slot.group_knockout, slot.group_knockout_shape) = (look.isolate, look.knockout, look.knockout_shape);
        } else {
            (slot.opacity, slot.blend) = (look.opacity, look.blend);
        }
    }
    settle_series_paints(doc, before)
}

/// Would [`capture_series_object_opacity`] change what the graph stores for `edited`? Reads the document without copying
/// it.
pub fn series_object_opacity_differs(doc: &Document, edited: &[NodeId]) -> bool {
    let mut after: HashMap<(NodeId, usize, bool), ObjectOpacity> = HashMap::new();
    let stored = |graph: NodeId, index: usize, group: bool| {
        let spec = doc.node(graph).and_then(|n| n.extras().graph.as_deref());
        let slot = spec.and_then(|g| g.series_paints.get(index));
        slot.map_or_else(ObjectOpacity::default, |slot| {
            if group {
                ObjectOpacity {
                    opacity: slot.group_opacity,
                    blend: slot.group_blend,
                    isolate: slot.group_isolate,
                    knockout: slot.group_knockout,
                    knockout_shape: slot.group_knockout_shape,
                }
            } else {
                ObjectOpacity { opacity: slot.opacity, blend: slot.blend, ..ObjectOpacity::default() }
            }
        })
    };
    for (graph, index, group, look) in object_opacity_captures(doc, edited) {
        after.insert((graph, index, group), look);
    }
    after.into_iter().any(|((graph, index, group), look)| stored(graph, index, group) != look)
}

/// The series groups among `ids`, for an edit that changes only what a group's transparency has beyond its opacity and
/// blend mode (isolation, knockout and knockout shape), which the graph keeps for series groups alone.
pub fn series_groups_among(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    ids.iter().copied().filter(|id| doc.node(*id).is_some_and(|n| n.extras().series_index.is_some())).collect()
}

/// An object's transparency as a graph keeps it: the object opacity and blend mode (None for 100% and Normal), and for a
/// series group its isolation, knockout (None for neutral) and knockout shape. Paths keep the first two only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ObjectOpacity {
    opacity: Option<f32>,
    blend: Option<BlendMode>,
    isolate: bool,
    knockout: Option<vectorcraft_doc::Knockout>,
    knockout_shape: bool,
}

/// Series counts for the graphs encountered during an operation that leaves their data rows unchanged.
#[derive(Default)]
pub struct SeriesCounts(HashMap<NodeId, usize>);

#[cfg(feature = "test-access")]
thread_local! {
    /// The number of graph series counts computed on this thread.
    pub static SERIES_COUNT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl SeriesCounts {
    fn group_index(&mut self, group: &Node, graph: &Node) -> Option<usize> {
        let index = group.extras().series_index.and_then(|i| usize::try_from(i).ok())?;
        let spec = graph.extras().graph.as_deref()?;
        let count = self.0.entry(graph.id).or_insert_with(|| {
            #[cfg(feature = "test-access")]
            SERIES_COUNT_SCANS.update(|count| count + 1);
            spec.series_count()
        });
        (index < *count).then_some(index)
    }

    /// Whether `group` belongs to a series in its parent graph.
    pub fn is_group(&mut self, doc: &Document, group: &Node) -> bool {
        group.extras().series_index.is_some()
            && doc.parent_of(group.id).and_then(|id| doc.node(id)).is_some_and(|graph| self.group_index(group, graph).is_some())
    }
}

/// The series `id` belongs to when it is a graph series group or a path directly in one, as [`series_members`] finds
/// it. Looked up through its parents, with no pass over the document.
fn series_group_or_mark(doc: &Document, id: NodeId, counts: &mut SeriesCounts) -> Option<SeriesRef> {
    let node = doc.node(id)?;
    let chain = doc.ancestry(id)?;
    let parent = doc.node(*chain.iter().rev().nth(1)?)?;
    let mut in_graph = |group: &Node, graph: &Node| {
        let index = counts.group_index(group, graph)?;
        Some(SeriesRef { graph: graph.id, group: group.id, index })
    };
    if let Some(r) = in_graph(node, parent) {
        return Some(r);
    }
    // Only the paths the graph draws again, not the copy of a graph design.
    if !matches!(node.kind, NodeKind::Path { .. }) {
        return None;
    }
    in_graph(parent, doc.node(*chain.iter().rev().nth(2)?)?)
}

/// The graph, series, whether it is the series group itself (`true`) or a path directly in it, and the object
/// transparency of each of `edited` that is one of those, in order. Each object is looked up through its parents
/// ([`series_group_or_mark`]), so an edit of a few objects does not read the rest of the document.
fn object_opacity_captures(doc: &Document, edited: &[NodeId]) -> Vec<(NodeId, usize, bool, ObjectOpacity)> {
    let mut counts = SeriesCounts::default();
    edited
        .iter()
        .filter_map(|id| {
            let r = series_group_or_mark(doc, *id, &mut counts)?;
            let group = r.group == *id;
            let node = doc.node(*id)?;
            let mut look = ObjectOpacity {
                opacity: (node.opacity < 1.0).then_some(node.opacity),
                blend: (node.blend != BlendMode::Normal).then_some(node.blend),
                ..ObjectOpacity::default()
            };
            if group {
                look.isolate = node.isolate;
                look.knockout = (node.knockout != vectorcraft_doc::Knockout::Neutral).then_some(node.knockout);
                look.knockout_shape = node.knockout_shape;
            }
            Some((r.graph, r.index, group, look))
        })
        .collect()
}

/// Series `i`'s group (`group`) with the object opacity, blend mode, isolation, knockout and knockout shape the graph
/// keeps for it. An opacity read from a file is held to 0..1, and one that is not a number is left out.
pub(super) fn with_series_group_opacity(g: &GraphSpec, i: usize, mut group: Arc<Node>) -> Arc<Node> {
    let Some(slot) = g.series_paints.get(i) else { return group };
    let opacity = slot.group_opacity.filter(|o| o.is_finite()).map(|o| o.clamp(0.0, 1.0));
    if opacity.is_none() && slot.group_blend.is_none() && !slot.group_isolate && slot.group_knockout.is_none() && !slot.group_knockout_shape {
        return group;
    }
    let n = Arc::make_mut(&mut group);
    if let Some(o) = opacity {
        n.opacity = o;
    }
    if let Some(b) = slot.group_blend {
        n.blend = b;
    }
    if let Some(k) = slot.group_knockout {
        n.knockout = k;
    }
    n.isolate |= slot.group_isolate;
    n.knockout_shape |= slot.group_knockout_shape;
    group
}

/// Graph Data › Transpose row/column: categories become series and series categories.
pub fn transpose(g: &mut GraphSpec) {
    let cells = g.cells();
    let width = cells.iter().map(Vec::len).max().unwrap_or(0);
    let flipped: Vec<Vec<Option<f64>>> = (0..width).map(|s| cells.iter().map(|row| row.get(s).copied().flatten()).collect()).collect();
    std::mem::swap(&mut g.series, &mut g.categories);
    g.set_cells(flipped);
}

/// Graph Data › Switch x/y (scatter graphs): each series' y and x columns trade places, with their labels.
pub fn switch_xy(g: &mut GraphSpec) {
    let mut cells = g.cells();
    // Labels for every column, so each pair's labels trade places with its data.
    let width = cells.iter().map(Vec::len).max().unwrap_or(0).max(g.series.len());
    g.series.resize(width, String::new());
    for row in &mut cells {
        for pair in row.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
    }
    for pair in g.series.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    while g.series.last().is_some_and(String::is_empty) {
        g.series.pop();
    }
    g.set_cells(cells);
}

/// Every generated label of the document's graphs: its graph and what it shows. Inside a graph's Axes group the
/// value axis numbers come first and the category labels (one per category with a label) last; a scatter graph's
/// are all numbers, a radar graph's all categories. Legend groups hold legend labels, and a pie graph's own texts
/// name its pies.
fn graph_labels(doc: &Document) -> HashMap<NodeId, (NodeId, Role)> {
    let mut out = HashMap::new();
    doc.walk(|n| {
        let Some(g) = n.extras().graph.as_deref() else { return };
        for (id, role) in own_labels(n, g) {
            out.insert(id, (n.id, role));
        }
    });
    out
}

/// The labels a graph generates among `ids` (see [`graph_label_of`]), each graph's labels read once.
pub fn graph_labels_among(doc: &Document, ids: &[NodeId]) -> std::collections::HashSet<NodeId> {
    let mut own = HashMap::new();
    ids.iter().copied().filter(|id| graph_label_of(doc, *id, &mut own).is_some()).collect()
}

/// The paragraph style the graph keeps for the kind of each generated label among `ids` (`None`: the Normal one),
/// which the label itself may differ from until the graph is drawn again.
pub fn kept_label_para_styles(doc: &Document, ids: impl Iterator<Item = NodeId>) -> HashMap<NodeId, Option<String>> {
    let mut own = HashMap::new();
    ids.filter_map(|id| {
        let (graph, role) = graph_label_of(doc, id, &mut own)?;
        let spec = doc.node(graph)?.extras().graph.as_deref()?;
        Some((id, label_para(&spec.label_styles, role).style_name))
    })
    .collect()
}

/// `characters`, the styles to give type objects in their own sizes, as the graph keeps them for the kinds of the generated
/// labels among those objects: along its own axes and unscaled. A label still has the scale of a graph that was scaled, or
/// sheared along another axis than its own, until the graph is drawn again. Other type is left out.
pub fn kept_label_characters(doc: &Document, characters: &HashMap<NodeId, CharStyle>) -> HashMap<NodeId, CharStyle> {
    let mut own = HashMap::new();
    let mut out = HashMap::new();
    for (id, style) in characters {
        let Some((graph, _)) = graph_label_of(doc, *id, &mut own) else { continue };
        let Some(NodeKind::Text(t)) = doc.node(*id).map(|n| &n.kind) else { continue };
        let mut style = style.clone();
        if let Some(scale) = t.style_scale() {
            let stretch = label_stretch(doc, graph);
            // Rounding alone leaves the sizes exactly as they are.
            let unit = |v: f64| if (v - 1.0).abs() <= 1e-9 { 1.0 } else { v };
            let (points, horizontal) = (unit(scale.points / stretch), unit(scale.horizontal * stretch));
            lengths(&mut style).into_iter().flatten().for_each(|v| *v *= points);
            style.h_scale *= horizontal;
        }
        out.insert(*id, style);
    }
    out
}

/// The graph and kind of generated label `id`, as [`graph_labels`] finds it. Only the graphs among its parent and
/// grandparent are read, with no pass over the document; `own` keeps each graph's labels read so far.
fn graph_label_of(doc: &Document, id: NodeId, own: &mut HashMap<NodeId, HashMap<NodeId, Role>>) -> Option<(NodeId, Role)> {
    if !doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))) {
        return None;
    }
    let chain = doc.ancestry(id)?;
    // The nearer graph first: [`graph_labels`] visits it later, so its entry is the one kept.
    for graph in chain.iter().rev().skip(1).take(2) {
        let Some(n) = doc.node(*graph) else { continue };
        let Some(spec) = n.extras().graph.as_deref() else { continue };
        let labels = own.entry(*graph).or_insert_with(|| own_labels(n, spec).into_iter().collect());
        if let Some(role) = labels.get(&id) {
            return Some((*graph, *role));
        }
    }
    None
}

/// The labels that graph `n` generates.
pub fn labels_of(n: &Node) -> Vec<NodeId> {
    n.extras().graph.as_deref().map_or_else(Vec::new, |g| own_labels(n, g).into_iter().map(|(id, _)| id).collect())
}

/// The generated labels of graph `n` (with spec `g`) and what each shows, as [`graph_labels`] finds them.
fn own_labels(n: &Node, g: &GraphSpec) -> Vec<(NodeId, Role)> {
    let mut out = vec![];
    for c in n.children().into_iter().flatten() {
        match (&c.kind, c.name.as_deref(), c.extras().series_index) {
            (NodeKind::Text(_), _, _) if g.kind == GraphKind::Pie => {
                out.push((c.id, Role::Category));
            }
            (NodeKind::Group { .. }, Some("Legend"), None) if !is_axes_group(c) => {
                for t in c.children().into_iter().flatten().filter(|t| matches!(t.kind, NodeKind::Text(_))) {
                    out.push((t.id, Role::Legend));
                }
            }
            (NodeKind::Group { .. }, _, None) if is_axes_group(c) => {
                let texts: Vec<NodeId> = c.children().into_iter().flatten().filter(|t| matches!(t.kind, NodeKind::Text(_))).map(|t| t.id).collect();
                let cats = match g.kind {
                    GraphKind::Scatter => 0,
                    GraphKind::Radar => texts.len(),
                    _ => g.categories.iter().take(g.rows.len().max(1)).filter(|c| !c.is_empty()).count().min(texts.len()),
                };
                for (i, t) in texts.iter().enumerate() {
                    out.push((*t, if i + cats >= texts.len() { Role::Category } else { Role::Value }));
                }
            }
            _ => {}
        }
    }
    out
}

/// Set the labels of graph node `n` (a copy outside any document) in a new graph's label formats: the character and
/// paragraph formats the graph keeps for them are dropped, with the mark that its legend labels' fill is their own, and
/// each label takes its kind's default character style, unscaled (keeping its rotation and the graph's slant), and default
/// paragraph attributes, keeping its alignment and where it starts. A pie's legend label on a dark wedge is white, as a redraw
/// sets it. The labels are RGB black and white until [`plain_type_colors`] gives them those of the document they go
/// into. Every other object in the graph goes to `other`. The rest of the graph's art, and what its labels say, stay
/// as they are.
pub fn plain_labels(n: &mut Node, other: &dyn Fn(&mut Node)) {
    fn plain(l: &mut vectorcraft_doc::LabelStyles) {
        (l.values, l.categories, l.legend) = (None, None, None);
        (l.values_para, l.categories_para, l.legend_para) = (None, None, None);
        l.legend_fill_set = false;
    }
    // Which legend labels a redraw sets on a dark wedge, read while the labels are as the graph drew them.
    let on_dark = match n.extras().graph.as_deref() {
        Some(g) if g.kind == GraphKind::Pie && g.legend && g.pie_legend_in_wedges => {
            let mut redraw = g.clone();
            plain(&mut redraw.label_styles);
            redrawn_on_dark(n, &redraw).unwrap_or_else(|| legend_on_dark(n, g))
        }
        _ => HashMap::new(),
    };
    let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) else { return };
    plain(&mut g.label_styles);
    let Some(g) = n.extras().graph.as_deref() else { return };
    let roles: HashMap<NodeId, Role> = own_labels(n, g).into_iter().collect();
    // A label of a slanted graph is measured along the graph's own axes, where its slant is no part of it.
    let axes = if g.shear == 0.0 { Affine::IDENTITY } else { g.axes() };
    struct Plain<'a> {
        roles: HashMap<NodeId, Role>,
        axes: Affine,
        other: &'a dyn Fn(&mut Node),
    }
    fn visit(c: &mut Node, p: &Plain) {
        let role = p.roles.get(&c.id).copied();
        if let (Some(role), NodeKind::Text(t)) = (role, &mut c.kind) {
            let plain = GraphSpec::default();
            let justify = t.para_at(0).justify;
            let text = t.plain_text();
            t.runs = vec![vectorcraft_doc::TextRun { text, style: label_style(&plain, role, ColorMode::Rgb), inline: None }];
            let mut para = label_para(&plain.label_styles, role);
            para.justify = justify;
            t.set_all_paras(para);
            // The label loses its scale and keeps its rotation (and a reflection) and the graph's slant, so it stays
            // turned and slanted with the rest of the graph's art.
            let [a, b, c, d, _, _] = (p.axes.inverse() * t.xf).as_coeffs();
            let flip = if a * d - b * c < 0.0 { Affine::scale_non_uniform(1.0, -1.0) } else { Affine::IDENTITY };
            t.xf = Affine::translate(t.xf.translation()) * p.axes * Affine::rotate(b.atan2(a)) * flip;
            refresh_bounds(t);
            return;
        }
        // The Axes and Legend groups, and any other group of the graph's own, are looked through.
        if role.is_none() && matches!(c.kind, NodeKind::Group { .. }) && c.extras().graph.is_none() {
            for k in c.children_mut().into_iter().flatten() {
                visit(Arc::make_mut(k), p);
            }
            return;
        }
        (p.other)(c);
    }
    let p = Plain { roles, axes, other };
    for c in n.children_mut().into_iter().flatten() {
        visit(Arc::make_mut(c), &p);
    }
    set_legend_fills(n, &on_dark, ColorMode::Rgb, |_, _| true);
}

/// Give the type in `n` that a paste reset its colors, once the paste has converted the colors of `n`. The labels of each
/// graph that [`plain_labels`] set take the black and white of color mode `mode`: a label that is still dark takes the
/// black and a light one the white. All other type goes to `paint`.
pub fn plain_type_colors(n: &mut Node, mode: ColorMode, paint: &dyn Fn(&mut TextObject)) {
    fn visit(n: &mut Node, labels: &HashSet<NodeId>, mode: ColorMode, paint: &dyn Fn(&mut TextObject)) {
        if let NodeKind::Text(t) = &mut n.kind {
            if !labels.contains(&n.id) {
                paint(t);
                return;
            }
            for r in &mut t.runs {
                r.style.fill = Paint::solid(if is_dark(&r.style.fill) { default_black(mode) } else { default_white(mode) });
            }
            return;
        }
        let own: Option<HashSet<NodeId>> = n.extras().graph.as_deref().map(|g| own_labels(n, g).into_iter().map(|(id, _)| id).collect());
        for c in n.children_mut().into_iter().flatten() {
            visit(Arc::make_mut(c), own.as_ref().unwrap_or(labels), mode, paint);
        }
    }
    visit(n, &HashSet::new(), mode, paint);
}

/// Give each legend label of graph `n` in `on_dark` characters in color mode `mode`'s white (`true`) or black. White ones
/// knock out, and black ones overprint when the graph keeps that for its legend labels, as a redraw draws them. Only the
/// characters whose fill, given with whether their label is on a dark wedge, `takes` accepts change.
fn set_legend_fills(n: &mut Node, on_dark: &HashMap<NodeId, bool>, mode: ColorMode, takes: impl Fn(&Paint, bool) -> bool) {
    if on_dark.is_empty() {
        return;
    }
    let overprint = n.extras().graph.as_deref().is_some_and(|g| label_style(g, Role::Legend, mode).overprint_fill);
    // The legend labels are in the graph's Legend group.
    for c in n.children_mut().into_iter().flatten() {
        if !c.children().into_iter().flatten().any(|t| on_dark.contains_key(&t.id)) {
            continue;
        }
        for t in Arc::make_mut(c).children_mut().into_iter().flatten() {
            let Some(dark) = on_dark.get(&t.id) else { continue };
            let fill = Paint::solid(if *dark { default_white(mode) } else { default_black(mode) });
            let changes = |now: &Paint| *now != fill && takes(now, *dark);
            if !matches!(&t.kind, NodeKind::Text(text) if text.runs.iter().any(|r| changes(&r.style.fill))) {
                continue;
            }
            if let NodeKind::Text(text) = &mut Arc::make_mut(t).kind {
                for r in text.runs.iter_mut().filter(|r| changes(&r.style.fill)) {
                    (r.style.fill, r.style.overprint_fill) = (fill.clone(), overprint && !dark);
                }
            }
        }
    }
}

/// Whether each wedge of the pies in a tree shows a dark fill ([`wedge_shades`]). The tree is number 0, and the art of
/// each opacity mask in it has a number of its own, one for all the objects that share it.
#[derive(Default)]
pub struct WedgeShades {
    /// The number of the mask art of each masked object, by the number of the art the object is in and its id.
    masks: HashMap<(usize, NodeId), usize>,
    /// The wedges of each pie, by the number of the art it is in and its id.
    pies: HashMap<(usize, NodeId), Vec<bool>>,
}

impl WedgeShades {
    /// Read `n`, an object of the art with the number `within`, and the objects in it. `numbers` has the mask art read.
    fn read(&mut self, n: &Node, within: usize, numbers: &mut HashMap<*const Node, usize>) {
        if let Some(g) = n.extras().graph.as_deref()
            && g.kind == GraphKind::Pie
            && g.legend
            && g.pie_legend_in_wedges
            && !g.label_styles.legend_fill_is_own()
        {
            self.pies.insert((within, n.id), pie_wedges(n).iter().map(|w| w.dark).collect());
        }
        if let Some(mask) = n.extras().mask.as_deref() {
            let next = numbers.len() + 1;
            let number = *numbers.entry(Arc::as_ptr(&mask.art)).or_insert(next);
            self.masks.insert((within, n.id), number);
            if number == next {
                self.read(&mask.art, number, numbers);
            }
        }
        for c in n.children().into_iter().flatten() {
            self.read(c, within, numbers);
        }
    }

    /// Add to `changed` the pies of `n`, an object of `art` with the number `within`, that show another darkness than
    /// was read. `seen` has the mask art visited: objects that shared a mask can each have their own copy of it now.
    fn note_changed(&self, n: &Node, (art, within): (PieArt, usize), seen: &mut HashSet<*const Node>, changed: &mut ReshadedPies) {
        if n.extras().graph.is_some()
            && let Some(before) = self.pies.get(&(within, n.id))
            && pie_wedges(n).iter().map(|w| w.dark).ne(before.iter().copied())
        {
            changed.insert((art, n.id));
        }
        if let Some(mask) = n.extras().mask.as_deref()
            && let Some(number) = self.masks.get(&(within, n.id))
        {
            let art = Arc::as_ptr(&mask.art);
            if seen.insert(art) {
                self.note_changed(&mask.art, (Some(art), *number), seen, changed);
            }
        }
        for c in n.children().into_iter().flatten() {
            self.note_changed(c, (art, within), seen, changed);
        }
    }
}

/// The art a pie is in: that of an opacity mask by its address, or `None` for the tree itself.
type PieArt = Option<*const Node>;

/// A pie by the art it is in and its id.
type Pie = (PieArt, NodeId);

/// The pies of a tree whose wedges changed their darkness.
type ReshadedPies = HashSet<Pie>;

/// Call `f` with the art and the id of each object of `n`, which is in `art`, opacity masks included. Art that objects
/// share as a mask is visited once, `seen` holding it.
fn walk_with_art(n: &Node, art: PieArt, seen: &mut HashSet<*const Node>, f: &mut impl FnMut(Pie)) {
    f((art, n.id));
    if let Some(mask) = n.extras().mask.as_deref() {
        let within = Arc::as_ptr(&mask.art);
        if seen.insert(within) {
            walk_with_art(&mask.art, Some(within), seen, f);
        }
    }
    for c in n.children().into_iter().flatten() {
        walk_with_art(c, art, seen, f);
    }
}

/// Whether each wedge shows a dark fill, for each pie in `n` (`n` itself or one inside it, opacity-mask art included)
/// with Legends in Wedges whose legend labels' fill is not their own, so a redraw sets it by its wedge. Read before the
/// colors linked to a swatch change (a paste, a swatch edit), for [`follow_wedge_shades`].
pub fn wedge_shades(n: &Node) -> WedgeShades {
    let mut out = WedgeShades::default();
    out.read(n, 0, &mut HashMap::new());
    out
}

/// Give the legend labels of each pie in `n` that [`wedge_shades`] read as `was` the contrast a redraw sets, where a
/// wedge now shows a fill of the other darkness: white on a dark wedge, black on a light one, in color mode `mode`. Pies
/// whose wedges all kept their darkness keep their labels as they are. `masks` is for all the trees of one pass, whose
/// objects go on sharing their opacity masks.
pub fn follow_wedge_shades(n: &mut Node, was: &WedgeShades, mode: ColorMode, masks: &mut RestoredMasks) {
    let changed = reshaded_pies(n, was);
    if !changed.is_empty() {
        restore_contrast(n, None, &changed, mode, masks);
    }
}

/// The graphs that generate the legend labels among `ids`, each once, with the first of those labels.
pub fn legend_label_graphs(doc: &Document, ids: &[NodeId]) -> Vec<(NodeId, NodeId)> {
    let mut own = HashMap::new();
    let mut seen = HashSet::new();
    ids.iter()
        .filter_map(|id| Some((graph_label_of(doc, *id, &mut own)?, *id)))
        .filter(|((graph, role), _)| *role == Role::Legend && seen.insert(*graph))
        .map(|((graph, _), id)| (graph, id))
        .collect()
}

/// Give the white characters of the legend labels among `ids` whose pie picks their fill
/// ([`GraphSpec::picks_legend_fill`]) the black fill and the overprint the pie keeps, so that an edit of their styles sees
/// the attributes a redraw starts from. [`set_wedge_contrast`] draws them white again.
pub fn drop_wedge_contrast(doc: &mut Document, ids: &[NodeId]) {
    let mode = doc.color_mode;
    let mut own = HashMap::new();
    let picked: Vec<(NodeId, CharStyle)> = ids
        .iter()
        .filter_map(|id| {
            let (graph, role) = graph_label_of(doc, *id, &mut own)?;
            let g = doc.node(graph)?.extras().graph.as_deref()?;
            (role == Role::Legend && g.picks_legend_fill()).then(|| (*id, label_style(g, role, mode)))
        })
        .collect();
    let converted: LazyCell<Vec<[f32; 3]>> = LazyCell::new(converted_black_and_white);
    for (id, kept) in picked {
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { continue };
        for r in t.runs.iter_mut().filter(|r| !is_dark(&r.style.fill) && black_or_white(&r.style.fill, &converted)) {
            (r.style.fill, r.style.overprint_fill) = (kept.fill.clone(), kept.overprint_fill);
        }
    }
}

/// Give the white characters of the legend labels of graph `n` the black of color mode `mode` when the graph picks their
/// fill ([`GraphSpec::picks_legend_fill`]), as [`drop_wedge_contrast`] does for some labels.
pub fn drop_label_contrast(n: &mut Node, mode: ColorMode) {
    if n.extras().graph.as_deref().is_some_and(picks_legend_fill) {
        let on_light: HashMap<NodeId, bool> = legend_labels(n).into_iter().map(|t| (t.id, false)).collect();
        let converted: LazyCell<Vec<[f32; 3]>> = LazyCell::new(converted_black_and_white);
        set_legend_fills(n, &on_light, mode, |fill, _| !is_dark(fill) && black_or_white(fill, &converted));
    }
}

/// Give the black and white legend labels of graph `n` the contrast a redraw sets when the graph picks their fill
/// ([`GraphSpec::picks_legend_fill`]): white on a dark wedge, black on a light one.
pub fn set_label_contrast(n: &mut Node, mode: ColorMode) {
    if n.extras().graph.as_deref().is_some_and(picks_legend_fill) {
        restore_own_contrast(n, mode);
    }
}

/// [`set_label_contrast`] for each of `graphs`.
pub fn set_wedge_contrast(doc: &mut Document, graphs: &[NodeId]) {
    let mode = doc.color_mode;
    for graph in graphs {
        if let Some(n) = doc.node_mut(*graph) {
            set_label_contrast(n, mode);
        }
    }
}

/// The art of the opacity masks whose legend labels one pass over some trees has set, in one color mode
/// ([`follow_wedge_shades`]). By the art before and the pies in it that were set: trees can have a mask in common and
/// differ in the pies that changed.
#[derive(Default)]
pub struct RestoredMasks(HashMap<(*const Node, Vec<Pie>), RestoredMask>);

struct RestoredMask {
    /// The art before, kept so that no other art gets its address.
    _was: Arc<Node>,
    art: Arc<Node>,
}

impl RestoredMasks {
    /// `art`, the art of an opacity mask, with the labels of `pies` set ([`restore_contrast`]). `None` when it holds none
    /// of them.
    fn restored(&mut self, art: &Arc<Node>, pies: &ReshadedPies, mode: ColorMode) -> Option<Arc<Node>> {
        let within = Arc::as_ptr(art);
        let (mut held, mut found) = (vec![], HashSet::new());
        walk_with_art(art, Some(within), &mut HashSet::new(), &mut |pie| {
            if pies.contains(&pie) && found.insert(pie) {
                held.push(pie);
            }
        });
        if held.is_empty() {
            return None;
        }
        let key = (within, held);
        if let Some(known) = self.0.get(&key) {
            return Some(Arc::clone(&known.art));
        }
        let mut restored = (**art).clone();
        restore_contrast(&mut restored, Some(within), pies, mode, self);
        let restored = Arc::new(restored);
        self.0.insert(key, RestoredMask { _was: Arc::clone(art), art: Arc::clone(&restored) });
        Some(restored)
    }
}

/// The pies in `n` that [`wedge_shades`] read as `was` with a wedge that now shows a fill of the other darkness.
fn reshaded_pies(n: &Node, was: &WedgeShades) -> ReshadedPies {
    let mut changed = HashSet::new();
    if !was.pies.is_empty() {
        was.note_changed(n, (None, 0), &mut HashSet::new(), &mut changed);
    }
    changed
}

/// Run `recolor`, which changes paints in the art of `d` and adds, removes or moves no object, then give the legend
/// labels of each pie in that art ([`Document::art_roots`]) the contrast of its wedges ([`follow_wedge_shades`]). Only
/// trees holding a pie whose labels change are copied. Returns what `recolor` does, the number of paints it changed.
pub fn recolor_with_wedge_labels(d: &mut Document, recolor: impl FnOnce(&mut Document) -> usize) -> usize {
    let was: Vec<WedgeShades> = d.art_roots().map(|n| wedge_shades(n)).collect();
    let recolored = recolor(d);
    if recolored > 0 && was.iter().any(|w| !w.pies.is_empty()) {
        let mode = d.color_mode;
        let mut masks = RestoredMasks::default();
        for (n, was) in d.art_roots_mut().zip(&was) {
            let changed = reshaded_pies(n, was);
            if !changed.is_empty() {
                restore_contrast(Arc::make_mut(n), None, &changed, mode, &mut masks);
            }
        }
    }
    recolored
}

/// Set the legend labels of pie `n` as a redraw in a document of color mode `mode` sets them on their wedges. Only black
/// characters on a dark wedge and white ones on a light wedge change ([`black_or_white`]); characters in another color
/// keep it.
fn restore_own_contrast(n: &mut Node, mode: ColorMode) {
    let on_dark = match n.extras().graph.as_deref() {
        Some(g) => redrawn_on_dark(n, g).unwrap_or_else(|| legend_on_dark(n, g)),
        None => HashMap::new(),
    };
    let converted: LazyCell<Vec<[f32; 3]>> = LazyCell::new(converted_black_and_white);
    set_legend_fills(n, &on_dark, mode, |fill, dark| is_dark(fill) == dark && black_or_white(fill, &converted));
}

/// Set the legend labels of `pies` in `n`, which is in `art` (`n` itself or ones inside it, opacity-mask art included),
/// as a redraw in a document of color mode `mode` sets them on their wedges ([`restore_own_contrast`]). The labels in an
/// opacity mask that objects share are set once.
fn restore_contrast(n: &mut Node, art: PieArt, pies: &ReshadedPies, mode: ColorMode, masks: &mut RestoredMasks) {
    if pies.contains(&(art, n.id)) {
        restore_own_contrast(n, mode);
    }
    let holds = |c: &Node| {
        let mut found = false;
        walk_with_art(c, art, &mut HashSet::new(), &mut |pie| found |= pies.contains(&pie));
        found
    };
    if let Some(restored) = n.extras().mask.as_ref().and_then(|m| masks.restored(&m.art, pies, mode))
        && let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
    {
        m.art = restored;
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds(c) {
            restore_contrast(Arc::make_mut(c), art, pies, mode, masks);
        }
    }
}

/// Whether `fill` is a solid color, linked to a swatch or not, of the black or white a graph draws its legend labels in:
/// the default black or white of either color mode, however it shows; a near neutral (channels within 0.04 of each
/// other) that shows with every channel at most 0.2 or at least 0.9, since a color conversion can turn a label's black
/// into a dark gray with a slight cast; or a color that shows as one of `converted` ([`converted_black_and_white`]) to
/// within 0.01 in each channel. A dark red or a pale pink is none of these. The limits are VectorCraft's own values.
fn black_or_white(fill: &Paint, converted: &LazyCell<Vec<[f32; 3]>>) -> bool {
    fill.color().is_some_and(|c| {
        if [ColorMode::Rgb, ColorMode::Cmyk].into_iter().any(|mode| c == default_black(mode) || c == default_white(mode)) {
            return true;
        }
        let shown = c.to_rgb();
        let [r, g, b] = shown;
        let (low, high) = (r.min(g).min(b), r.max(g).max(b));
        (high - low <= 0.04 && (high <= 0.2 || low >= 0.9)) || converted.iter().any(|like| like.iter().zip(shown).all(|(x, y)| (x - y).abs() <= 0.01))
    })
}

/// The default black and white of each color mode converted to the other one with every rendering intent through the
/// active color settings, as they show. Absolute colorimetric conversion gives white the tint of the paper.
fn converted_black_and_white() -> Vec<[f32; 3]> {
    use vectorcraft_color::cms::{self, Intent, Model};
    let settings = cms::active();
    let mut shown = vec![];
    for (from, to) in [(ColorMode::Rgb, Model::Cmyk), (ColorMode::Cmyk, Model::Rgb)] {
        for color in [default_black(from), default_white(from)] {
            shown.extend(Intent::ALL.map(|intent| settings.convert(&color, to, intent).to_rgb()));
        }
    }
    shown
}

/// The legend labels of graph `n`: the type in its Legend group, as [`own_labels`] finds them.
pub(super) fn legend_labels(n: &Node) -> Vec<&Node> {
    legend_in(n.children().map_or(&[], |c| c.as_slice()))
}

/// The value and category labels of graph `n`: the type in its Axes group, as [`own_labels`] finds them.
pub(super) fn axis_labels(n: &Node) -> Vec<&Node> {
    let axes = n.children().into_iter().flatten().filter(|c| is_axes_group(c));
    let labels = axes.flat_map(|c| c.children().into_iter().flatten()).map(|t| t.as_ref());
    labels.filter(|t| matches!(t.kind, NodeKind::Text(_))).collect()
}

/// The type in the Legend group among a graph's `children`.
fn legend_in(children: &[Arc<Node>]) -> Vec<&Node> {
    children
        .iter()
        .filter(|c| matches!(c.kind, NodeKind::Group { .. }) && c.name.as_deref() == Some("Legend") && c.extras().series_index.is_none())
        .flat_map(|c| c.children().into_iter().flatten())
        .map(|t| t.as_ref())
        .filter(|t| matches!(t.kind, NodeKind::Text(_)))
        .collect()
}

/// A pie wedge: its series, its outline and whether the fill it shows is dark.
struct Wedge {
    series: u32,
    bounds: craft_geom::Rect,
    path: craft_geom::BezPath,
    dark: bool,
}

/// The wedges of pie `n` (the paths of its series groups), in paint order.
fn pie_wedges(n: &Node) -> Vec<Wedge> {
    wedges_in(n.children().map_or(&[], |c| c.as_slice()))
}

/// The wedges among a pie's `children`, as [`pie_wedges`] finds them.
fn wedges_in(children: &[Arc<Node>]) -> Vec<Wedge> {
    let mut wedges = vec![];
    for c in children {
        let Some(series) = c.extras().series_index else { continue };
        c.walk(&mut |m| {
            if let NodeKind::Path { path, .. } = &m.kind {
                let path = path.to_bezpath();
                wedges.push(Wedge { series, bounds: path.bounding_box(), path, dark: is_dark(&shown_paint(m, true).0) });
            }
        });
    }
    wedges
}

/// The text of the label of each series of graph `g` in its wedges, with the series that show it (several when series
/// share a name).
fn series_by_label(g: &GraphSpec) -> HashMap<String, Vec<u32>> {
    let mut names: HashMap<String, Vec<u32>> = HashMap::new();
    for (s, name) in g.series.iter().enumerate() {
        if let Ok(s) = u32::try_from(s) {
            names.entry(name.replace('|', "\n")).or_default().push(s);
        }
    }
    names
}

/// The legend labels of pie `n`, each with whether a redraw from spec `g` sets it on a dark wedge, by the fill each wedge
/// of `n` shows now. The pie is drawn again apart from any document, which places each label in its wedge as `g` sets
/// it and tells each label's series. Each redrawn wedge takes the fill of the wedge of `n` of its series with the same
/// bounds, and each legend label of `n` is the nearest redrawn one with the same text, places measured in the bounds of
/// all the wedges. `None` when a wedge or a label has no counterpart of its own, or a wedge out of its place in paint
/// order has several (art or labels added, removed, edited or restyled since the pie was drawn).
fn redrawn_on_dark(n: &Node, g: &GraphSpec) -> Option<HashMap<NodeId, bool>> {
    use craft_geom::kurbo::ParamCurveNearest;
    // Each series name that shows a label is drawn with a mark and its index after it, which moves no line, so each
    // redrawn label tells its series.
    const MARK: char = '\u{1f}';
    let mut marked = g.clone();
    for (s, name) in marked.series.iter_mut().enumerate() {
        if !super::labels::blank_label(name) {
            name.push(MARK);
            name.push_str(&s.to_string());
        }
    }
    let legend = legend_labels(n);
    let mut scratch = Document::new(1.0, 1.0);
    let art = super::generate::generate(&mut scratch, &marked);
    let redrawn = legend_in(&art);
    let now = pie_wedges(n);
    let mut wedges = wedges_in(&art);
    if redrawn.len() != legend.len() || wedges.len() != now.len() {
        return None;
    }
    // Places are measured in the bounds of all the wedges, since the pie may have been moved or resized since it was drawn.
    let frame = |ws: &[Wedge]| ws.iter().map(|w| w.bounds).reduce(|a, b| a.union(b));
    let (Some(was), Some(is)) = (frame(&wedges), frame(&now)) else { return None };
    let at = |f: craft_geom::Rect, p: craft_geom::Point| ((p.x - f.x0) / f.width().max(1e-9), (p.y - f.y0) / f.height().max(1e-9));
    let corners = |f: craft_geom::Rect, w: &Wedge| {
        let (a, b) = (at(f, craft_geom::Point::new(w.bounds.x0, w.bounds.y0)), at(f, craft_geom::Point::new(w.bounds.x1, w.bounds.y1)));
        [a.0, a.1, b.0, b.1]
    };
    // A wedge and a redrawn one are the same wedge when they show the same series with the same bounds. Wedges are
    // compared this many times in all, labels included; past it, nothing is matched.
    let mut budget: usize = 1 << 20;
    let mut copied_wedges: HashMap<u32, Vec<(usize, [f64; 4])>> = HashMap::new();
    for (k, w) in now.iter().enumerate() {
        copied_wedges.entry(w.series).or_default().push((k, corners(is, w)));
    }
    // The wedge in the same place in paint order when its bounds are the same, else the one of the series whose bounds
    // are nearest, when they are the same to within 0.001 of the whole; each copied wedge is matched once.
    let off = |c: &[f64; 4], d: &[f64; 4]| c.iter().zip(d).map(|(p, q)| (p - q).abs()).fold(0.0, f64::max);
    let mut used = vec![false; now.len()];
    let mut fills = Vec::with_capacity(wedges.len());
    for (i, r) in wedges.iter().enumerate() {
        let c = corners(was, r);
        let k = match now.get(i) {
            Some(w) if w.series == r.series && off(&c, &corners(is, w)) <= 1e-7 => i,
            _ => {
                let group = copied_wedges.get(&r.series)?;
                if budget < group.len() {
                    return None;
                }
                budget -= group.len();
                let (k, d) = group.iter().map(|(k, d)| (*k, off(&c, d))).min_by(|a, b| a.1.total_cmp(&b.1))?;
                if d > 1e-3 {
                    return None;
                }
                k
            }
        };
        if std::mem::replace(used.get_mut(k)?, true) {
            return None;
        }
        fills.push(now.get(k)?.dark);
    }
    for (r, dark) in wedges.iter_mut().zip(fills) {
        r.dark = dark;
    }
    // Each label's words and origin, in the frame of its pie's wedges.
    let place = |labels: &[&Node], f| {
        labels
            .iter()
            .map(|t| match &t.kind {
                NodeKind::Text(text) => Some((text.plain_text(), at(f, text.xf * craft_geom::Point::ORIGIN))),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
    };
    let (Some(copied), Some(mut drawn)) = (place(&legend, is), place(&redrawn, was)) else { return None };
    // The series of each redrawn label, and its words without the mark.
    let mut series = Vec::with_capacity(drawn.len());
    for (words, _) in &mut drawn {
        let (said, s) = words.rsplit_once(MARK)?;
        let s: usize = s.parse().ok()?;
        let name = g.series.get(s)?;
        if *said != name.replace('|', "\n") {
            return None;
        }
        series.push((s, name.as_str()));
        words.truncate(said.len());
    }
    // Each label is the nearest redrawn label that says the same, and no two labels are the same redrawn one.
    let mut same: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, (words, _)) in drawn.iter().enumerate() {
        same.entry(words.as_str()).or_default().push(j);
    }
    let mut taken = vec![false; drawn.len()];
    let mut matched = Vec::with_capacity(copied.len());
    for (words, p) in &copied {
        let group = same.get(words.as_str())?;
        if budget < group.len() {
            return None;
        }
        budget -= group.len();
        let away = |j: &usize| drawn.get(*j).map_or(f64::INFINITY, |(_, q)| (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2));
        let j = *group.iter().min_by(|a, b| away(a).total_cmp(&away(b)))?;
        if std::mem::replace(taken.get_mut(j)?, true) {
            return None;
        }
        matched.push(j);
    }
    let mut by_series: HashMap<u32, Vec<&Wedge>> = HashMap::new();
    for w in &wedges {
        by_series.entry(w.series).or_default().push(w);
    }
    // A redraw puts the middle of a label's lines (its series name split at `|` and line breaks, at the default leading)
    // 0.35 of the label size below a point inside its wedge, at the label's origin across. The label is on the nearest
    // wedge of its series to that point, the one holding it. When the wedges of the series are all dark or all light, the
    // place does not matter.
    let uniform: HashMap<u32, Option<bool>> =
        by_series.iter().map(|(s, ws)| (*s, ws.first().map(|w| w.dark).filter(|d| ws.iter().all(|w| w.dark == *d)))).collect();
    let ls = label_size(g, Role::Legend);
    let mut out = HashMap::new();
    for (t, j) in legend.iter().zip(matched) {
        let (Some(r), Some((s, name))) = (redrawn.get(j), series.get(j).copied()) else { return None };
        let s = u32::try_from(s).ok()?;
        if let Some(Some(dark)) = uniform.get(&s) {
            out.insert(t.id, *dark);
            continue;
        }
        let NodeKind::Text(text) = &r.kind else { return None };
        let middle = name.split(['|', '\n']).count().saturating_sub(1) as f64 * ls * 1.2 / 2.0;
        let point = text.xf * craft_geom::Point::new(0.0, middle - ls * 0.35);
        let named = by_series.get(&s)?;
        if budget < named.len() {
            return None;
        }
        budget -= named.len();
        // The nearest wedge, measured exactly only while its bounds are nearer than the nearest one found so far.
        let to_box = |b: craft_geom::Rect| {
            let (dx, dy) = ((b.x0 - point.x).max(point.x - b.x1).max(0.0), (b.y0 - point.y).max(point.y - b.y1).max(0.0));
            dx * dx + dy * dy
        };
        let away = |w: &Wedge| {
            if w.path.contains(point) { 0.0 } else { w.path.segments().map(|seg| seg.nearest(point, 1e-3).distance_sq).fold(f64::INFINITY, f64::min) }
        };
        let mut by_box: Vec<(f64, &Wedge)> = named.iter().map(|w| (to_box(w.bounds), *w)).collect();
        by_box.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(f64, bool)> = None;
        for (near, w) in by_box {
            if best.is_some_and(|b| near >= b.0) {
                break;
            }
            let d = away(w);
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, w.dark));
            }
        }
        out.insert(t.id, best?.1);
    }
    Some(out)
}

/// The legend labels of graph `n` (a pie with Legends in Wedges, its labels where it drew them), each with whether a
/// redraw sets it on a dark wedge, by the fill each wedge shows now. A label is placed by the point a redraw centers it
/// on, which lies inside its wedge: the wedge holding it of the series the label names (the nearest one when none holds
/// it), or of any series when the label names none. When the wedges of the series a label names are all dark or all
/// light, the label's place does not matter.
pub fn legend_on_dark(n: &Node, g: &GraphSpec) -> HashMap<NodeId, bool> {
    wedge_contrast(&legend_labels(n), &pie_wedges(n), g)
}

/// The point a redraw centers legend label `text` of series `name` on, in a pie of spec `g` whose legend labels are
/// `ls` points: 0.35 of the label size above where a redraw (`label` in `labels.rs`) puts the middle of the label's
/// lines, at the label's origin across. The lines are those of the series name, split at `|` and line breaks, at the
/// default leading; with kept paragraph attributes, a redraw puts the middle of the first and last baselines there
/// instead, when each of those lines that holds characters has one baseline and the first and last hold characters.
fn label_anchor(text: &vectorcraft_doc::TextObject, name: &str, g: &GraphSpec, ls: f64) -> craft_geom::Point {
    let lines: Vec<&str> = name.split(['|', '\n']).collect();
    let ys: Vec<f64> = text.baselines().map(|(a, _)| a.y).collect();
    let set = lines.iter().filter(|l| !l.is_empty()).count();
    let ends_set = lines.first().is_some_and(|l| !l.is_empty()) && lines.last().is_some_and(|l| !l.is_empty());
    let middle = match (ys.first(), ys.last()) {
        (Some(first), Some(last)) if g.label_styles.legend_para.is_some() && ends_set && ys.len() == set => (first + last) / 2.0,
        _ => lines.len().saturating_sub(1) as f64 * ls * 1.2 / 2.0,
    };
    text.xf * craft_geom::Point::new(0.0, middle - ls * 0.35)
}

/// Most wedges [`wedge_contrast`] measures for one pie's legend labels together.
const WEDGE_MEASUREMENTS: usize = 1 << 20;

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The limit [`wedge_budget`] gives on this thread: [`WEDGE_MEASUREMENTS`] unless a test sets a lower one, so that a
    /// test of the limit uses a small pie.
    pub static WEDGE_BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(WEDGE_MEASUREMENTS) };
}

/// Most wedges [`wedge_contrast`] measures: [`WEDGE_MEASUREMENTS`].
#[cfg(not(any(test, feature = "test-access")))]
fn wedge_budget() -> usize {
    WEDGE_MEASUREMENTS
}

/// Most wedges [`wedge_contrast`] measures: [`WEDGE_MEASUREMENTS`], or the lower limit a test set in [`WEDGE_BUDGET`].
#[cfg(any(test, feature = "test-access"))]
fn wedge_budget() -> usize {
    WEDGE_BUDGET.with(std::cell::Cell::get)
}

/// [`legend_on_dark`] for legend labels `legend` of a pie of spec `g` with wedges `wedges`.
fn wedge_contrast(legend: &[&Node], wedges: &[Wedge], g: &GraphSpec) -> HashMap<NodeId, bool> {
    use craft_geom::kurbo::ParamCurveNearest;
    let mut out = HashMap::new();
    if legend.is_empty() {
        return out;
    }
    let mut by_series: HashMap<u32, Vec<&Wedge>> = HashMap::new();
    for w in wedges {
        by_series.entry(w.series).or_default().push(w);
    }
    // For each label text, the wedges of the series that show it, and how many of them are dark.
    let named_wedges: HashMap<String, (Vec<&Wedge>, usize)> = series_by_label(g)
        .into_iter()
        .map(|(name, series)| {
            let named: Vec<&Wedge> = series.iter().filter_map(|s| by_series.get(s)).flatten().copied().collect();
            let darks = named.iter().filter(|w| w.dark).count();
            (name, (named, darks))
        })
        .collect();
    let none = (vec![], 0);
    // For each label text, the first series name that shows it (names that differ only in `|` against a line break of
    // their own show the same text, and nothing in the label tells them apart).
    let mut series_names: HashMap<String, &str> = HashMap::new();
    for name in &g.series {
        series_names.entry(name.replace('|', "\n")).or_insert(name.as_str());
    }
    let ls = label_size(g, Role::Legend);
    // The search for the nearest wedge looks at this many wedges in all; past it, a label takes the contrast most of the
    // wedges of its series show.
    let mut budget = wedge_budget();
    for t in legend {
        let NodeKind::Text(text) = &t.kind else { continue };
        let id = t.id;
        let words = text.plain_text();
        let (named, darks) = named_wedges.get(&words).unwrap_or(&none);
        let darks = *darks;
        if (darks == 0 || darks == named.len())
            && let Some(w) = named.first()
        {
            out.insert(id, w.dark);
            continue;
        }
        let name = series_names.get(&words).map_or_else(|| words.replace('\n', "|"), |s| (*s).to_owned());
        let at = label_anchor(text, &name, g, ls);
        if named.is_empty() {
            let cost = wedges.len();
            let dark = budget >= cost && wedges.iter().any(|w| w.dark && w.bounds.contains(at) && w.path.contains(at));
            budget = budget.saturating_sub(cost);
            out.insert(id, dark);
            continue;
        }
        if budget < named.len() {
            out.insert(id, darks * 2 > named.len());
            continue;
        }
        budget -= named.len();
        // The nearest wedge, measured exactly only while its bounds are nearer than the nearest one found so far.
        let to_box = |r: craft_geom::Rect| {
            let (dx, dy) = ((r.x0 - at.x).max(at.x - r.x1).max(0.0), (r.y0 - at.y).max(at.y - r.y1).max(0.0));
            dx * dx + dy * dy
        };
        let away = |w: &Wedge| {
            if w.path.contains(at) { 0.0 } else { w.path.segments().map(|s| s.nearest(at, 1e-3).distance_sq).fold(f64::INFINITY, f64::min) }
        };
        let mut by_box: Vec<(f64, &Wedge)> = named.iter().map(|w| (to_box(w.bounds), *w)).collect();
        by_box.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = (f64::INFINITY, darks * 2 > named.len());
        for (near, w) in by_box {
            if near >= best.0 {
                break;
            }
            let d = away(w);
            if d < best.0 {
                best = (d, w.dark);
            }
        }
        out.insert(id, best.1);
    }
    out
}

/// Keep the anti-aliasing method `method` given to graph labels `ids` for every label of their kind, as
/// [`capture_label_styles`] keeps a formatting change. Returns whether a kept method changed.
pub fn capture_label_anti_alias(doc: &mut Document, ids: &[NodeId], method: vectorcraft_doc::text::TypeAntiAlias) -> bool {
    let labels = graph_labels(doc);
    let mut kinds: Vec<(NodeId, Role)> = ids.iter().filter_map(|id| labels.get(id).copied()).collect();
    kinds.sort_by_key(|(g, r)| (g.0, *r as u8));
    kinds.dedup();
    let mut changed = false;
    for (graph, role) in kinds {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = match role {
            Role::Value => &mut spec.label_styles.values_anti_alias,
            Role::Category => &mut spec.label_styles.categories_anti_alias,
            Role::Legend => &mut spec.label_styles.legend_anti_alias,
        };
        changed |= *slot != Some(method);
        *slot = Some(method);
    }
    changed
}

/// Keep a formatting change made to graph labels `ids` (Character or Appearance, on the whole graph or on labels
/// picked with Group Selection) for every label of their kind: `change` is applied to the kind's kept style (or
/// the default one), so the labels look the same when the graph is drawn again. Called inside the same edit, so
/// they undo together. A kind that keeps no style and that `change` leaves at the default style keeps none, unless
/// `change` sets the legend fill. `change` sets sizes as the labels show them ([`change_shown_sizes`]). Returns whether a
/// kept style changed.
pub fn capture_label_styles(doc: &mut Document, ids: &[NodeId], change: &dyn Fn(&mut CharStyle)) -> bool {
    capture_label_styles_by(doc, &[((), ids)], true, &|_, st| change(st))
}

/// [`capture_label_styles`], except that a kind that keeps no style keeps the default style when `change` leaves it
/// unchanged, for a command that gives character attributes (a size equal to the labels' own, for example).
pub fn capture_label_styles_given(doc: &mut Document, ids: &[NodeId], change: &dyn Fn(&mut CharStyle)) -> bool {
    capture_label_styles_by(doc, &[((), ids)], false, &|_, st| change(st))
}

/// [`capture_label_styles`], or [`capture_label_styles_given`] without `unless_default`, for labels in `groups` that
/// `change` styles by the value of their group. The groups are taken in order, and the document's labels are read once.
pub fn capture_label_styles_by<T, I: AsRef<[NodeId]>>(
    doc: &mut Document,
    groups: &[(T, I)],
    unless_default: bool,
    change: &dyn Fn(&T, &mut CharStyle),
) -> bool {
    if groups.iter().all(|(_, ids)| ids.as_ref().is_empty()) {
        return false;
    }
    let labels = graph_labels(doc);
    let mut changed = false;
    for (value, ids) in groups {
        let change = |st: &mut CharStyle| change(value, st);
        for (graph, role) in kinds_among(&labels, ids.as_ref()) {
            let change = change_shown_sizes(label_stretch(doc, graph), &change);
            changed |= store_label_style(doc, graph, role, &change, unless_default);
        }
    }
    changed
}

/// The attributes of `style` in points along the height of its type, which a transform of the type scales alike. Auto
/// leading has none.
fn lengths(style: &mut CharStyle) -> [Option<&mut f64>; 6] {
    [
        Some(&mut style.size),
        style.leading.as_mut(),
        Some(&mut style.baseline_shift),
        Some(&mut style.tcy_up_down),
        Some(&mut style.tcy_left_right),
        Some(&mut style.warichu_gap),
    ]
}

/// The [`type_stretch`] of graph `graph`.
fn label_stretch(doc: &Document, graph: NodeId) -> f64 {
    doc.node(graph).and_then(|n| n.extras().graph.as_deref()).map_or(1.0, type_stretch)
}

/// `change`, which sets sizes as a graph's labels show them, as a change to a style the graph keeps along its own axes,
/// where the type is `points` times shorter ([`label_stretch`]). A size `change` leaves alone stays exactly as it was.
fn change_shown_sizes(points: f64, change: &dyn Fn(&mut CharStyle)) -> impl Fn(&mut CharStyle) {
    move |style: &mut CharStyle| {
        if points == 1.0 {
            return change(style);
        }
        let mut was = style.clone();
        lengths(style).into_iter().flatten().for_each(|v| *v *= points);
        style.h_scale /= points;
        let mut shown = style.clone();
        change(style);
        for ((now, shown), was) in lengths(style).into_iter().zip(lengths(&mut shown)).zip(lengths(&mut was)) {
            let Some(now) = now else { continue };
            *now = match (shown, was) {
                (Some(shown), Some(was)) if *shown == *now => *was,
                _ => *now / points,
            };
        }
        style.h_scale = if style.h_scale == shown.h_scale { was.h_scale } else { style.h_scale * points };
    }
}

/// Apply `change` to the style graph `graph` keeps for its labels of kind `role` (or the default one). A `change` that
/// sets the fill of legend labels marks it as set on them, so a black one stays black on dark pie wedges. Returns whether
/// the kept style or that mark changed. With `unless_default`, a kind that keeps no style and that `change` leaves at
/// the default style keeps none, unless `change` sets the legend fill.
fn store_label_style(doc: &mut Document, graph: NodeId, role: Role, change: &dyn Fn(&mut CharStyle), unless_default: bool) -> bool {
    let mode = doc.color_mode;
    let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { return false };
    let was = label_style(spec, role, mode);
    let mut style = was.clone();
    // The kept fill can already be the one `change` sets (black, the default): `change` sets the fill when it gives one
    // of two different fills something else.
    let sets_fill = role == Role::Legend
        && [Paint::None, Paint::solid(Color::BLACK)].into_iter().any(|fill| {
            let mut probe = CharStyle { fill: fill.clone(), ..style.clone() };
            change(&mut probe);
            probe.fill != fill
        });
    change(&mut style);
    let styles = &mut spec.label_styles;
    let slot = match role {
        Role::Value => &mut styles.values,
        Role::Category => &mut styles.categories,
        Role::Legend => &mut styles.legend,
    };
    if unless_default && slot.is_none() && style == was && !(sets_fill && !styles.legend_fill_set) {
        return false;
    }
    let mut changed = slot.as_ref() != Some(&style);
    *slot = Some(style);
    if sets_fill && !styles.legend_fill_set {
        styles.legend_fill_set = true;
        changed = true;
    }
    changed
}

/// Keep a paragraph change made to all of the text of graph labels `ids` (Paragraph, on the whole graph or on labels
/// picked with Group Selection) for every label of their kind, as [`capture_label_styles`] does for character
/// formats. Returns whether kept attributes changed, or the error `change` returns for the kept attributes.
pub fn capture_label_paragraphs(doc: &mut Document, ids: &[NodeId], change: &dyn Fn(&mut vectorcraft_doc::ParaStyle) -> Result<()>) -> Result<bool> {
    let mut changed = false;
    for (graph, role) in label_kinds(doc, ids) {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let mut para = label_para(&spec.label_styles, role);
        change(&mut para)?;
        let slot = match role {
            Role::Value => &mut spec.label_styles.values_para,
            Role::Category => &mut spec.label_styles.categories_para,
            Role::Legend => &mut spec.label_styles.legend_para,
        };
        changed |= slot.as_ref() != Some(&para);
        *slot = Some(para);
    }
    Ok(changed)
}

/// Run `change` on type in the character style and paragraph attributes labels of each kind are drawn with in a document
/// of color mode `mode`, and keep in graph `g` those it changed, so that labels a style edit changed look the same when
/// the graph is drawn again. `given` is the fill the edited styles now give the legend labels. When `change` leaves them
/// that fill, it is their own, black included. Otherwise, on a graph that colors its legend labels itself
/// ([`picks_legend_fill`]), their fill stays the graph's black or white.
pub fn update_kept_labels(g: &mut GraphSpec, mode: ColorMode, given: Option<&Paint>, change: &mut dyn FnMut(&mut vectorcraft_doc::TextObject)) {
    let picks_fill = picks_legend_fill(g);
    for role in [Role::Value, Role::Category, Role::Legend] {
        let (style, para) = (label_style(g, role, mode), label_para(&g.label_styles, role));
        let styles = &mut g.label_styles;
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "0", style.clone());
        t.para = para.clone();
        change(&mut t);
        let own = role == Role::Legend && given.is_some() && t.runs.first().map(|r| &r.style.fill) == given;
        if let Some(r) = t.runs.first_mut().filter(|_| picks_fill && role == Role::Legend && !own) {
            r.style.fill.clone_from(&style.fill);
        }
        let now = t.runs.into_iter().next().map(|r| r.style).filter(|st| own || *st != style);
        if own {
            styles.legend_fill_set = true;
        } else if now.is_some() && role == Role::Legend {
            styles.mark_own_legend_fill();
        }
        let (kept, kept_para) = match role {
            Role::Value => (&mut styles.values, &mut styles.values_para),
            Role::Category => (&mut styles.categories, &mut styles.categories_para),
            Role::Legend => (&mut styles.legend, &mut styles.legend_para),
        };
        if now.is_some() {
            *kept = now;
        }
        if t.para != para {
            *kept_para = Some(t.para);
        }
    }
}

/// The object rows graph label `n` shows ([`vectorcraft_doc::LabelRows`]): the paint, weight, opacity, blend mode and
/// overprint of its topmost visible fill and stroke row, its object opacity and blend mode, and where those rows paint. A
/// placed gradient is kept without its placement, so it fits each label it lands on, with its aspect ratio and focal
/// point. `None`: no visible row, opaque and Normal.
pub fn label_rows(n: &Node) -> Option<vectorcraft_doc::LabelRows> {
    use vectorcraft_doc::AppearanceItem;
    let items = &n.appearance.items;
    let top = |fill: bool| items.iter().rposition(|it| it.is_fill() == fill && it.visible());
    let opacity = |o: f32| (o != 1.0).then_some(o);
    let blend = |b: BlendMode| (b != BlendMode::Normal).then_some(b);
    let unplaced = super::unplaced_in_shape;
    let mut rows = vectorcraft_doc::SeriesPaint { opacity: opacity(n.opacity), blend: blend(n.blend), ..Default::default() };
    let (fill, stroke) = (top(true), top(false));
    if let Some(f) = fill.and_then(|i| items.get(i)) {
        (rows.fill, rows.fill_opacity, rows.fill_blend) = (Some(unplaced(f.paint())), opacity(f.opacity()), blend(f.blend()));
        rows.fill_overprint = f.overprint();
    }
    if let Some(AppearanceItem::Stroke(st)) = stroke.and_then(|i| items.get(i)) {
        (rows.stroke, rows.stroke_width, rows.stroke_opacity, rows.stroke_blend) =
            (Some(unplaced(&st.paint)), Some(st.width), opacity(st.opacity), blend(st.blend));
        rows.stroke_overprint = st.overprint;
    }
    let contents = n.appearance.contents_at();
    let below = [fill, stroke].into_iter().flatten().filter(|i| *i < contents).fold(0u8, |k, _| k + 1);
    let rows = vectorcraft_doc::LabelRows {
        paint: rows,
        below: (below > 0).then_some(below),
        stroke_under: matches!((fill, stroke), (Some(f), Some(s)) if s < f),
    };
    (rows != vectorcraft_doc::LabelRows::default()).then_some(rows)
}

/// The graph and kind of graph line `id`: a path directly in a graph's Axes group. Looked up through its parents, with no
/// pass over the document.
pub fn graph_line(doc: &Document, id: NodeId) -> Option<(NodeId, Line)> {
    let line = doc.node(id)?;
    if !matches!(line.kind, NodeKind::Path { .. }) {
        return None;
    }
    let path = doc.ancestry(id)?;
    let [.., graph, axes, _] = path.as_slice() else { return None };
    let spec = doc.node(*graph)?.extras().graph.as_deref()?;
    Some((*graph, line_in(spec, doc.node(*axes)?, line)?))
}

/// Whether `n` is the Axes group directly inside a graph.
pub fn is_graph_axes(doc: &Document, n: &Node) -> bool {
    is_axes_group(n) && doc.parent_of(n.id).and_then(|id| doc.node(id)).is_some_and(|parent| parent.extras().graph.is_some())
}

/// Whether a graph child is its Axes group. Untagged groups use the generated name.
fn is_axes_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && n.extras().series_index.is_none() && (n.extras().graph_axes || n.name.as_deref() == Some("Axes"))
}

/// The kind of graph line `line` is when `axes` is the Axes group of a graph drawn from `spec` and `line` a path directly
/// in it. A radar graph's rings are its closed paths; its spokes, open, are axis lines.
fn line_in(spec: &GraphSpec, axes: &Node, line: &Node) -> Option<Line> {
    if !is_axes_group(axes) {
        return None;
    }
    let NodeKind::Path { path, .. } = &line.kind else { return None };
    Some(if spec.kind == GraphKind::Radar && path.is_closed() { Line::Ring } else { Line::Axis })
}

/// The graph lines among `ids`, each with its graph and kind, from the back to the front and each once: a later line's
/// capture replaces an earlier one's, so the frontmost line of a kind sets what the kind keeps.
fn lines_of(doc: &Document, ids: &[NodeId]) -> Vec<(NodeId, NodeId, Line)> {
    let mut out: Vec<(NodeId, NodeId, Line)> = ids.iter().filter_map(|id| graph_line(doc, *id).map(|(g, line)| (*id, g, line))).collect();
    out.sort_by_cached_key(|(id, ..)| doc.index_path(*id));
    out.dedup_by_key(|(id, ..)| *id);
    out
}

/// Which of the object rows ([`label_rows`]) a graph label or line shows its kind keeps after an edit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// All of them.
    All,
    /// Only the object opacity and blend mode; the fill and stroke rows stay as the kind keeps them.
    Object,
    /// The fill and stroke rows; the object opacity and blend mode stay as the kind keeps them.
    Rows,
    /// The fill row with `fill`, the stroke row with `stroke`, and the object opacity and blend mode with `object`; the
    /// others stay as the kind keeps them. Each row keeps its place relative to the characters; a row taken from the
    /// label or line paints above a kept row on the same side of them, unless the label or line shows it below its own row
    /// of that kind.
    Kinds { fill: bool, stroke: bool, object: bool },
}

/// The kinds (true: fill) of the rows in `rows` from the bottom up, each with whether it paints below the characters.
fn row_places(rows: &vectorcraft_doc::LabelRows) -> Vec<(bool, bool)> {
    let order = if rows.stroke_under { [false, true] } else { [true, false] };
    let has = |fill: bool| if fill { rows.paint.fill.is_some() } else { rows.paint.stroke.is_some() };
    let below = usize::from(rows.below.unwrap_or(0));
    order.into_iter().filter(|k| has(*k)).enumerate().map(|(i, k)| (k, i < below)).collect()
}

/// Where the rows paint when the row of kind `taken` (true: fill) comes from `shown` and the row of the other kind from
/// `kept`, each keeping its place relative to the characters: `below` and `stroke_under` of [`vectorcraft_doc::LabelRows`].
fn merged_places(kept: &vectorcraft_doc::LabelRows, shown: &vectorcraft_doc::LabelRows, taken: bool) -> (Option<u8>, bool) {
    let in_shown = row_places(shown);
    let t = in_shown.iter().copied().find(|p| p.0 == taken);
    let o = row_places(kept).into_iter().find(|p| p.0 != taken);
    let order = match (t, o) {
        (Some(t), Some(o)) => {
            // Rows on different sides of the characters: the one below them is lower. On the same side: as the label or
            // line shows them, else the taken row on top.
            let at = |kind: bool| in_shown.iter().position(|p| p.0 == kind);
            let o_first = if t.1 != o.1 {
                o.1
            } else {
                match (at(!taken), at(taken)) {
                    (Some(o_at), Some(t_at)) => o_at < t_at,
                    _ => true,
                }
            };
            if o_first { vec![o, t] } else { vec![t, o] }
        }
        (t, o) => t.into_iter().chain(o).collect(),
    };
    let below = order.iter().filter(|p| p.1).fold(0u8, |k, _| k + 1);
    ((below > 0).then_some(below), order.len() == 2 && !order[0].0)
}

/// `shown` with the parts of the rows `kept` keeps that `keep` leaves as they are.
fn keep_rows(kept: vectorcraft_doc::LabelRows, shown: vectorcraft_doc::LabelRows, keep: Keep) -> vectorcraft_doc::LabelRows {
    match keep {
        Keep::All => shown,
        Keep::Object => {
            let mut kept = kept;
            (kept.paint.opacity, kept.paint.blend) = (shown.paint.opacity, shown.paint.blend);
            kept
        }
        Keep::Rows => {
            let mut shown = shown;
            (shown.paint.opacity, shown.paint.blend) = (kept.paint.opacity, kept.paint.blend);
            shown
        }
        Keep::Kinds { fill, stroke, object } => {
            let places = match (fill, stroke) {
                (true, true) => (shown.below, shown.stroke_under),
                (false, false) => (kept.below, kept.stroke_under),
                (taken, _) => merged_places(&kept, &shown, taken),
            };
            let mut rows = shown;
            (rows.below, rows.stroke_under) = places;
            let (r, k) = (&mut rows.paint, kept.paint);
            if !object {
                (r.opacity, r.blend) = (k.opacity, k.blend);
            }
            if !fill {
                (r.fill, r.fill_opacity, r.fill_blend, r.fill_unit_box) = (k.fill, k.fill_opacity, k.fill_blend, k.fill_unit_box);
                r.fill_overprint = k.fill_overprint;
            }
            if !stroke {
                (r.stroke, r.stroke_width, r.stroke_opacity, r.stroke_blend, r.stroke_unit_box) =
                    (k.stroke, k.stroke_width, k.stroke_opacity, k.stroke_blend, k.stroke_unit_box);
                r.stroke_overprint = k.stroke_overprint;
            }
            rows
        }
    }
}

/// What lines of kind `line` keep (`slot`) after line `n` shows its rows ([`label_rows`]), of which `keep` says what is
/// taken from the line: `None` when that is how the graph draws them with no kept rows in a document of color mode
/// `mode`.
fn line_rows_after(
    slot: Option<&vectorcraft_doc::LabelRows>,
    line: Line,
    n: &Node,
    keep: Keep,
    mode: ColorMode,
) -> Option<vectorcraft_doc::LabelRows> {
    let shown = label_rows(n).unwrap_or_default();
    let mut rows = keep_rows(slot.cloned().unwrap_or_else(|| line.default_rows(mode)), shown, keep);
    if keep != Keep::Object {
        drop_unpainted_overprint(&mut rows.paint);
    }
    (!line.shows_default(&rows)).then_some(rows)
}

/// Keep the object rows ([`label_rows`]) of the graph lines among `ids` for every line of their kind (axis lines and tick
/// marks, or a radar graph's rings), the part of them `keep` says, even when a line already showed them. Returns whether
/// kept rows changed.
fn store_line_rows(doc: &mut Document, ids: &[NodeId], keep: Keep) -> bool {
    let mut changed = false;
    for (id, graph, line) in lines_of(doc, ids) {
        let Some(spec) = doc.node(graph).and_then(|n| n.extras().graph.as_deref()) else { continue };
        let Some(n) = doc.node(id) else { continue };
        let kept = line_rows_after(kept_line_rows(&spec.label_styles, line), line, n, keep, doc.color_mode);
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = line_slot(&mut spec.label_styles, line);
        changed |= *slot != kept;
        *slot = kept;
    }
    changed
}

/// Keep the object rows of graph lines `ids` for every line of their kind, as [`capture_label_rows`] keeps a label's,
/// for an edit that wrote their fill or stroke. Lines of a kind that the edit reached differently take the frontmost
/// one's rows. Called inside the same edit, so they undo together. Returns whether kept rows changed.
pub fn capture_line_rows(doc: &mut Document, ids: &[NodeId]) -> bool {
    store_line_rows(doc, ids, Keep::All)
}

/// [`capture_line_rows`] for an edit that wrote the fill and stroke rows of graph lines `ids` and left their object
/// opacity and blend mode alone: those stay as the kind keeps them, also when a line still shows other ones until the
/// graph is drawn again.
pub fn capture_line_fill_stroke_rows(doc: &mut Document, ids: &[NodeId]) -> bool {
    store_line_rows(doc, ids, Keep::Rows)
}

/// Keep, for every line of their kind, the attributes of the object rows ([`label_rows`]) that an edit changed on the
/// graph lines among `ids` (`before`: the document before the edit). The attributes the edit left alone stay as the kind
/// keeps them, also when a line still shows other ones until the graph is drawn again. Lines of a kind that the edit
/// changed differently take the frontmost one's attributes. Called inside the same edit, so they undo together. Returns
/// whether kept rows changed.
pub fn capture_line_changes(before: &Document, doc: &mut Document, ids: &[NodeId]) -> bool {
    let mut changed = false;
    let mode = doc.color_mode;
    for (id, graph, line) in lines_of(doc, ids) {
        let old = before.node(id).and_then(label_rows).unwrap_or_default();
        let new = doc.node(id).and_then(label_rows).unwrap_or_default();
        if old == new {
            continue;
        }
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = line_slot(&mut spec.label_styles, line);
        let mut rows = slot.clone().unwrap_or_else(|| line.default_rows(mode));
        let was_unpainted = stroke_unpainted(&rows);
        merge_row_edits(&mut rows, &old, &new);
        if old.paint.stroke != new.paint.stroke {
            keep_painted_stroke_weight(&mut rows, was_unpainted, &new.paint);
        }
        let kept = (!line.shows_default(&rows)).then_some(rows);
        changed |= *slot != kept;
        *slot = kept;
    }
    changed
}

/// Keep, for every line of their kind, the paint an edit wrote to row `at` of graph line `id` for each `(id, at)` in
/// `written` when that row is the line's topmost visible fill or stroke, also when the line already showed that paint:
/// the paint replaces the one its kind keeps from another line. The other attributes stay as the kind keeps them. Lines
/// of a kind take the frontmost one's paint. Called inside the same edit, so they undo together. Returns whether kept
/// rows changed.
pub fn capture_line_paint_writes(doc: &mut Document, written: &[(NodeId, usize)]) -> bool {
    let paint = RowWrites { paint: true, ..RowWrites::NONE };
    capture_line_row_writes(doc, written, paint, paint)
}

/// Which attributes of a fill or stroke row an edit wrote, for [`capture_line_row_writes`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowWrites {
    /// The paint.
    pub paint: bool,
    /// The weight (a stroke row only).
    pub weight: bool,
    /// The row's opacity.
    pub opacity: bool,
    /// The row's blend mode.
    pub blend: bool,
    /// Whether the row overprints.
    pub overprint: bool,
}

impl RowWrites {
    /// No attribute.
    pub const NONE: RowWrites = RowWrites { paint: false, weight: false, opacity: false, blend: false, overprint: false };
}

/// [`capture_line_paint_writes`] for the attributes `fill` says of a written fill row and `stroke` says of a written
/// stroke row: each is kept for every line of the kind as the line shows it, also when the line already showed it, in
/// place of what its kind keeps from another line.
pub fn capture_line_row_writes(doc: &mut Document, written: &[(NodeId, usize)], fill: RowWrites, stroke: RowWrites) -> bool {
    let ids: Vec<NodeId> = written.iter().map(|(id, _)| *id).collect();
    let lines = lines_of(doc, &ids);
    if lines.is_empty() {
        return false;
    }
    let written: HashSet<(NodeId, usize)> = written.iter().copied().collect();
    let mut changed = false;
    let mode = doc.color_mode;
    for (id, graph, line) in lines {
        let Some(n) = doc.node(id) else { continue };
        let items = &n.appearance.items;
        let wrote = |kind: bool| items.iter().rposition(|it| it.is_fill() == kind && it.visible()).is_some_and(|at| written.contains(&(id, at)));
        let on_fill = if wrote(true) { fill } else { RowWrites::NONE };
        let on_stroke = if wrote(false) { stroke } else { RowWrites::NONE };
        if on_fill == RowWrites::NONE && on_stroke == RowWrites::NONE {
            continue;
        }
        let shown = label_rows(n).unwrap_or_default().paint;
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = line_slot(&mut spec.label_styles, line);
        let mut rows = slot.clone().unwrap_or_else(|| line.default_rows(mode));
        let was_unpainted = stroke_unpainted(&rows);
        let k = &mut rows.paint;
        if on_fill.paint {
            if first_paint(&k.fill, &shown.fill) {
                k.fill_overprint = shown.fill_overprint;
            }
            k.fill = shown.fill.clone();
        }
        if on_fill.opacity {
            k.fill_opacity = shown.fill_opacity;
        }
        if on_fill.blend {
            k.fill_blend = shown.fill_blend;
        }
        if on_fill.overprint {
            k.fill_overprint = shown.fill_overprint;
        }
        if on_stroke.paint {
            if first_paint(&k.stroke, &shown.stroke) {
                k.stroke_overprint = shown.stroke_overprint;
            }
            k.stroke = shown.stroke.clone();
        }
        if on_stroke.weight {
            k.stroke_width = shown.stroke_width;
        }
        if on_stroke.opacity {
            k.stroke_opacity = shown.stroke_opacity;
        }
        if on_stroke.blend {
            k.stroke_blend = shown.stroke_blend;
        }
        if on_stroke.overprint {
            k.stroke_overprint = shown.stroke_overprint;
        }
        drop_unpainted_overprint(k);
        if on_stroke.paint {
            keep_painted_stroke_weight(&mut rows, was_unpainted, &shown);
        }
        let kept = (!line.shows_default(&rows)).then_some(rows);
        changed |= *slot != kept;
        *slot = kept;
    }
    changed
}

/// Give kept line rows whose stroke an edit painted the painted line's stroke weight (`shown`) when the kind kept no
/// stroke paint before the edit (`was_unpainted`) and keeps the zero weight a stroke set to None left. A non-zero kept
/// weight stays, and so do a zero weight kept with a painted stroke and a zero weight the painted line shows.
fn keep_painted_stroke_weight(rows: &mut vectorcraft_doc::LabelRows, was_unpainted: bool, shown: &vectorcraft_doc::SeriesPaint) {
    if was_unpainted
        && !stroke_unpainted(rows)
        && rows.paint.stroke_width.is_some_and(|w| w <= 0.0)
        && let Some(w) = shown.stroke_width.filter(|w| *w > 0.0)
    {
        rows.paint.stroke_width = Some(w);
    }
}

/// Do kept line rows keep no stroke paint?
fn stroke_unpainted(rows: &vectorcraft_doc::LabelRows) -> bool {
    rows.paint.stroke.as_ref().is_none_or(Paint::is_none)
}

/// Is `id` a graph line: a path directly in a graph's Axes group?
pub fn is_graph_line(doc: &Document, id: NodeId) -> bool {
    graph_line(doc, id).is_some()
}

/// Set each attribute of `rows` that differs between `old` and `new` as `new` has it.
fn merge_row_edits(rows: &mut vectorcraft_doc::LabelRows, old: &vectorcraft_doc::LabelRows, new: &vectorcraft_doc::LabelRows) {
    fn take<T: PartialEq + Clone>(kept: &mut T, old: &T, new: &T) {
        if old != new {
            *kept = new.clone();
        }
    }
    let (k, o, n) = (&mut rows.paint, &old.paint, &new.paint);
    if o.fill != n.fill && first_paint(&k.fill, &n.fill) {
        k.fill_overprint = n.fill_overprint;
    }
    if o.stroke != n.stroke && first_paint(&k.stroke, &n.stroke) {
        k.stroke_overprint = n.stroke_overprint;
    }
    take(&mut k.fill, &o.fill, &n.fill);
    take(&mut k.stroke, &o.stroke, &n.stroke);
    take(&mut k.stroke_width, &o.stroke_width, &n.stroke_width);
    take(&mut k.fill_opacity, &o.fill_opacity, &n.fill_opacity);
    take(&mut k.stroke_opacity, &o.stroke_opacity, &n.stroke_opacity);
    take(&mut k.fill_blend, &o.fill_blend, &n.fill_blend);
    take(&mut k.stroke_blend, &o.stroke_blend, &n.stroke_blend);
    take(&mut k.fill_overprint, &o.fill_overprint, &n.fill_overprint);
    take(&mut k.stroke_overprint, &o.stroke_overprint, &n.stroke_overprint);
    take(&mut k.opacity, &o.opacity, &n.opacity);
    take(&mut k.blend, &o.blend, &n.blend);
    drop_unpainted_overprint(k);
    take(&mut rows.below, &old.below, &new.below);
    take(&mut rows.stroke_under, &old.stroke_under, &new.stroke_under);
}

/// Does `new` give paint to a kept fill or stroke row (`kept`) without any? The overprint of a row without paint is not
/// kept ([`drop_unpainted_overprint`]), so the first paint brings the row's overprint along.
fn first_paint(kept: &Option<Paint>, new: &Option<Paint>) -> bool {
    kept.as_ref().is_none_or(Paint::is_none) && new.as_ref().is_some_and(|p| !p.is_none())
}

/// Keep no overprint for a kept graph label or line row that has no paint: no edit of the overprint would reach it.
fn drop_unpainted_overprint(kept: &mut vectorcraft_doc::SeriesPaint) {
    kept.fill_overprint &= kept.fill.as_ref().is_some_and(|p| !p.is_none());
    kept.stroke_overprint &= kept.stroke.as_ref().is_some_and(|p| !p.is_none());
}

/// Would [`store_line_rows`] with [`Keep::Object`] change what a graph keeps for the lines among `ids`? Reads the
/// document without copying it.
fn line_object_opacity_differs(doc: &Document, ids: &[NodeId]) -> bool {
    let mut kept: Vec<(NodeId, Line, Option<vectorcraft_doc::LabelRows>)> = vec![];
    for (id, graph, line) in lines_of(doc, ids) {
        let (Some(spec), Some(n)) = (doc.node(graph).and_then(|n| n.extras().graph.as_deref()), doc.node(id)) else { continue };
        let slot = match kept.iter().position(|(g, l, _)| *g == graph && *l == line) {
            Some(i) => kept.swap_remove(i).2,
            None => kept_line_rows(&spec.label_styles, line).cloned(),
        };
        kept.push((graph, line, line_rows_after(slot.as_ref(), line, n, Keep::Object, doc.color_mode)));
    }
    kept.into_iter().any(|(graph, line, rows)| {
        doc.node(graph).and_then(|n| n.extras().graph.as_deref()).is_some_and(|spec| kept_line_rows(&spec.label_styles, line) != rows.as_ref())
    })
}

/// Keep the object rows ([`label_rows`]) of graph labels `ids` for every label of their kind, as
/// [`capture_label_styles`] keeps a character format, even when a label already showed them: the last label of a kind
/// in the order of `ids` sets what that kind keeps. Objects other than type are left out before the graph's labels are
/// looked up. The graph lines among `ids` keep their rows for every line of their kind too ([`capture_line_rows`]).
/// Called inside the same edit, so they undo together. Returns whether kept rows changed.
pub fn capture_label_rows(doc: &mut Document, ids: &[NodeId]) -> bool {
    store_label_rows(doc, ids, Keep::All)
}

/// Keep the object opacity and blend mode of graph labels and graph lines `ids` for every label or line of their kind, as
/// [`capture_label_rows`] keeps them, and leave the kept fill and stroke rows as they are. Returns whether what the graph
/// keeps changed.
pub fn capture_label_object_opacity(doc: &mut Document, ids: &[NodeId]) -> bool {
    store_label_rows(doc, ids, Keep::Object)
}

/// Keep, for every label or line of their kind, the fill row (with `fill`) and the stroke row (with `stroke`) that graph
/// labels and graph lines `ids` show, and with `object` their object opacity and blend mode, as [`capture_label_rows`]
/// keeps them, for an edit that wrote only those: a row of the other kind stays as the kind keeps it, also when a label or
/// line still shows its own one until the graph is drawn again. Returns whether what the graph keeps changed.
pub fn capture_label_kind_rows(doc: &mut Document, ids: &[NodeId], (fill, stroke): (bool, bool), object: bool) -> bool {
    store_label_rows(doc, ids, Keep::Kinds { fill, stroke, object })
}

/// [`capture_label_kind_rows`] for the graph lines among `ids` alone.
pub fn capture_line_kind_rows(doc: &mut Document, ids: &[NodeId], (fill, stroke): (bool, bool), object: bool) -> bool {
    store_line_rows(doc, ids, Keep::Kinds { fill, stroke, object })
}

/// Copy the overprint of the topmost visible fill (`true`) or stroke (`false`) row of each graph label in `edited` into the
/// row of that kind that its kind of label keeps. The paint, weight, opacity and place of the kept row stay, also where the
/// label shows others until the graph is drawn again, and a kind that keeps no such row still keeps none. Later entries
/// replace earlier ones. Returns whether what a graph keeps changed.
pub fn capture_label_overprint(doc: &mut Document, edited: &[(NodeId, bool)]) -> bool {
    let mut own = HashMap::new();
    let captures: Vec<(NodeId, Role, bool, bool)> = edited
        .iter()
        .filter_map(|(id, fill)| {
            let (graph, role) = graph_label_of(doc, *id, &mut own)?;
            let row = doc.node(*id)?.appearance.items.iter().rev().find(|it| it.is_fill() == *fill && it.visible())?;
            Some((graph, role, *fill, row.overprint()))
        })
        .collect();
    let mut changed = false;
    for (graph, role, fill, on) in captures {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = match role {
            Role::Value => &mut spec.label_styles.values_rows,
            Role::Category => &mut spec.label_styles.categories_rows,
            Role::Legend => &mut spec.label_styles.legend_rows,
        };
        let Some(kept) = slot.as_mut().map(|rows| &mut rows.paint) else { continue };
        let (row, flag) = if fill { (&kept.fill, &mut kept.fill_overprint) } else { (&kept.stroke, &mut kept.stroke_overprint) };
        // The overprint of a row without paint is not kept ([`drop_unpainted_overprint`]).
        let on = on && row.as_ref().is_some_and(|p| !p.is_none());
        if *flag != on {
            *flag = on;
            changed = true;
        }
    }
    changed
}

/// Whether `shown`, a paint on graph art, is the paint `kept` that its graph keeps for it, gradients without their
/// placement, aspect ratio and focal point, which the overprint does not depend on.
///
/// Document Color Mode and Convert to Grayscale convert the default black and grays that the art shows like any color,
/// and those a graph keeps in black ink not at all or to the other color mode's: the RGB default converted
/// ([`is_converted`]) counts as the same paint as the default in either mode ([`rgb_default`]), and so does the gray that
/// Convert to Grayscale makes of the kept ink itself. Beside a kept solid black ink, another black counts only when it is
/// what the color settings of `doc` make of RGB black.
fn is_kept_paint(doc: &Document, kept: &Paint, shown: &Paint) -> bool {
    if super::unplaced(kept) == super::unplaced(shown) {
        return true;
    }
    let default = match kept {
        Paint::Solid { color, swatch: None, .. } => rgb_default(color),
        _ => None,
    };
    let Some(default) = default else { return is_converted(kept, shown) };
    if let Paint::Solid { color: ink @ Color::Cmyk { .. }, swatch: None, .. } = shown
        && default == Color::BLACK
    {
        use vectorcraft_color::cms::{Intent, Model};
        let cms = super::doc_cms(doc);
        return Intent::ALL.into_iter().any(|intent| near_cmyk(&cms.convert(&default, Model::Cmyk, intent), ink));
    }
    // The gray that the ink shows as can be lighter than the gray of the RGB default.
    if let (Paint::Solid { color: kept, .. }, Paint::Solid { color: Color::Gray { k }, swatch: None, .. }) = (kept, shown)
        && is_gray_of(kept, *k)
    {
        return true;
    }
    let default = Paint::solid(default);
    default == *shown || is_converted(&default, shown)
}

/// Is `k` the ink that Convert to Grayscale gives `color`?
fn is_gray_of(color: &Color, k: f32) -> bool {
    matches!(color.in_model(vectorcraft_color::cms::Model::Gray), Color::Gray { k: converted } if (k - converted).abs() < 0.005)
}

/// The RGB black or gray that a graph draws by default in place of `ink`, one of its default black inks.
fn rgb_default(ink: &Color) -> Option<Color> {
    let ring = [ColorMode::Cmyk, ColorMode::Rgb].map(|mode| Line::Ring.default_color(mode));
    let series = (0..SERIES_GRAYS.len()).map(|i| [ColorMode::Cmyk, ColorMode::Rgb].map(|mode| default_series_color(i, mode)));
    series.chain([ring]).find(|[cmyk, _]| cmyk == ink).map(|[_, rgb]| rgb)
}

/// Are `a` and `b` CMYK colors whose inks differ by less than 2% each?
fn near_cmyk(a: &Color, b: &Color) -> bool {
    match (a, b) {
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => {
            [(c, c2), (m, m2), (y, y2), (k, k2)].into_iter().all(|(a, b)| (a - b).abs() < 0.02)
        }
        _ => false,
    }
}

/// Is `shown` the RGB color `kept` converted to CMYK, through the CMYK profile or on the black plate only, or to grayscale?
fn is_converted(kept: &Paint, shown: &Paint) -> bool {
    use vectorcraft_color::cms::{self, Model};
    // The black ink of a black converted by a color profile is below 100%.
    const MIN_K: f32 = 0.85;
    let (Paint::Solid { color: kept @ Color::Rgb { .. }, swatch: None, .. }, Paint::Solid { color: shown, swatch: None, .. }) = (kept, shown) else {
        return false;
    };
    if let Color::Gray { k } = shown {
        return is_gray_of(kept, *k);
    }
    if *kept == Color::BLACK && vectorcraft_doc::overprint::is_black_ink(shown, MIN_K, true) {
        return true;
    }
    let near = |a: &Color| near_cmyk(a, shown);
    let profiles = cms::active();
    let intent = profiles.settings().intent;
    near(&profiles.convert(kept, Model::Cmyk, intent)) || near(&profiles.convert(&profiles.convert(kept, Model::Gray, intent), Model::Cmyk, intent))
}

/// The `rows` (a mark directly in a graph series group with a kind of row, fill `true` or stroke `false`) whose topmost
/// visible row of that kind has the paint the series keeps, or whose series keeps none and draws its default one. A mark
/// that shows another paint, left from before another mark set the kept one, takes the kept paint when the graph is drawn
/// again. A Filled Lines band with its own outline overprint or a stored marker stroke uses the generated black outline.
/// Otherwise the series' default line paint determines whether an overprinting outline counts.
pub fn rows_showing_series_paint(doc: &Document, mut rows: Vec<(NodeId, bool)>) -> Vec<(NodeId, bool)> {
    if rows.is_empty() {
        return rows;
    }
    let members = series_members(doc);
    let mut bands = SeriesBands::new();
    rows.retain(|(id, fill)| {
        let Some((r, n)) = members.get(id).zip(doc.node(*id)) else { return false };
        let Some(g) = doc.node(r.graph).and_then(|g| g.extras().graph.as_deref()) else { return false };
        let slot = g.series_paints.get(r.index);
        let kept = slot.and_then(|slot| if *fill { slot.fill.as_ref() } else { slot.stroke.as_ref() });
        let (band, banded) = if *fill {
            (false, false)
        } else {
            let drawn = bands.entry(r.group).or_insert_with(|| bands_in(doc, r.group));
            (drawn.ids.contains(id), drawn.draws_bands)
        };
        // An outline that knocks out takes the kept overprint off, whatever color the line has.
        if band && n.appearance.items.iter().rev().find(|it| !it.is_fill() && it.visible()).is_some_and(|it| !it.overprint()) {
            return true;
        }
        let shown = || shown_paint(n, *fill).0;
        if band && (kept.is_some_and(|paint| !paint.is_none()) || slot.is_some_and(|slot| slot.band_overprint.is_some())) {
            return is_kept_paint(doc, &Paint::solid(default_black(doc.color_mode)), &shown());
        }
        match kept {
            Some(kept) => is_kept_paint(doc, kept, &shown()),
            None => !banded || is_kept_paint(doc, &default_series_paint(r.index, doc.color_mode), &shown()),
        }
    });
    rows
}

/// `marks`, objects directly in graph series groups, without the Filled Lines bands: a series stores no stroke for its
/// bands, which keep their own outline ([`capture_series_top_paints`]). `bands` keeps what each series group was found to
/// draw.
pub fn without_bands(doc: &Document, mut marks: Vec<NodeId>, bands: &mut SeriesBands, counts: &mut SeriesCounts) -> Vec<NodeId> {
    marks.retain(|id| {
        let Some(r) = series_group_or_mark(doc, *id, counts) else { return false };
        !bands.entry(r.group).or_insert_with(|| bands_in(doc, r.group)).ids.contains(id)
    });
    marks
}

/// The stroke paint stored for a graph mark's series or a graph line's kind. None for a Filled Lines band and for an
/// object that is neither ([`is_graph_mark`]). `bands` as in [`without_bands`].
pub fn kept_graph_stroke<'a>(doc: &'a Document, id: NodeId, bands: &mut SeriesBands, counts: &mut SeriesCounts) -> Option<&'a Paint> {
    if let Some((graph, line)) = graph_line(doc, id) {
        let spec = doc.node(graph)?.extras().graph.as_deref()?;
        return kept_line_rows(&spec.label_styles, line)?.paint.stroke.as_ref();
    }
    let r = series_group_or_mark(doc, id, counts).filter(|r| r.group != id)?;
    if bands.entry(r.group).or_insert_with(|| bands_in(doc, r.group)).ids.contains(&id) {
        return None;
    }
    doc.node(r.graph)?.extras().graph.as_deref()?.series_paints.get(r.index)?.stroke.as_ref()
}

/// Whether object `id` is inside a graph.
pub fn in_graph(doc: &Document, id: NodeId) -> bool {
    doc.ancestry(id).is_some_and(|chain| chain.iter().any(|id| doc.node(*id).is_some_and(|n| n.extras().graph.is_some())))
}

/// Whether object `id` is a mark or line its graph draws again with what it keeps for them: a path directly in one of its
/// series groups or in its Axes group.
pub fn is_graph_mark(doc: &Document, id: NodeId, counts: &mut SeriesCounts) -> bool {
    graph_line(doc, id).is_some() || series_group_or_mark(doc, id, counts).is_some_and(|r| r.group != id)
}

/// The paints of a graph label or graph line that are not the ones its kind keeps ([`stale_paints`]), the fill and then the
/// stroke.
#[derive(Default)]
struct StalePaints {
    /// The paint of the topmost visible object row of that kind.
    rows: [bool; 2],
    /// The paint of each run of the characters. The white that a graph gives a legend label itself ([`picks_legend_fill`])
    /// counts as another fill.
    runs: Vec<[bool; 2]>,
}

/// Which paints of graph label or graph line `id` its kind does not keep; a kind that keeps none is drawn with its default
/// ones. `None`: neither a graph label nor a graph line. `own` holds the labels of the graphs looked at so far.
fn stale_paints(doc: &Document, id: NodeId, own: &mut HashMap<NodeId, HashMap<NodeId, Role>>) -> Option<StalePaints> {
    let n = doc.node(id)?;
    let spec = |graph: NodeId| doc.node(graph).and_then(|g| g.extras().graph.as_deref());
    let stale_rows = |kept: vectorcraft_doc::LabelRows| {
        let shown = label_rows(n).unwrap_or_default().paint;
        [(kept.paint.fill, shown.fill), (kept.paint.stroke, shown.stroke)]
            .map(|(kept, shown)| !is_kept_paint(doc, kept.as_ref().unwrap_or(&Paint::None), shown.as_ref().unwrap_or(&Paint::None)))
    };
    if let Some((graph, line)) = graph_line(doc, id) {
        let kept = kept_line_rows(&spec(graph)?.label_styles, line).cloned().unwrap_or_else(|| line.default_rows(doc.color_mode));
        return Some(StalePaints { rows: stale_rows(kept), ..Default::default() });
    }
    let (graph, role) = graph_label_of(doc, id, own)?;
    let g = spec(graph)?;
    let NodeKind::Text(t) = &n.kind else { return None };
    let l = &g.label_styles;
    let rows = match role {
        Role::Value => &l.values_rows,
        Role::Category => &l.categories_rows,
        Role::Legend => &l.legend_rows,
    };
    let style = label_style(g, role, doc.color_mode);
    // White in any color mode: Document Color Mode converts the white the graph gave them.
    let white = |fill: &Paint| vectorcraft_doc::overprint::is_paper_white(fill, &std::collections::BTreeSet::new());
    let whitens = role == Role::Legend && picks_legend_fill(g);
    let stale_run =
        |st: &CharStyle| [!is_kept_paint(doc, &style.fill, &st.fill) || (whitens && white(&st.fill)), !is_kept_paint(doc, &style.stroke, &st.stroke)];
    let runs = t.runs.iter().map(|r| stale_run(&r.style)).collect();
    Some(StalePaints { rows: stale_rows(rows.clone().unwrap_or_default()), runs })
}

/// Keep for every graph label and graph line of their kind the overprint that an edit changed on those among `ids`
/// (`before`: the document before the edit, which set overprint only). Each fill and stroke, on the characters and on the
/// object rows, counts only when it shows the paint its kind keeps: another one, left from before the kind took its paint,
/// would give its overprint to a paint the edit did not look at. On a graph that colors its legend labels itself
/// ([`picks_legend_fill`]), the fill of the ones it paints white does not count either: those never overprint.
pub fn capture_label_overprint_changes(mut before: Document, doc: &mut Document, ids: &[NodeId]) {
    let mut own = HashMap::new();
    // The fill of a pie's legend labels is kept only when those of one call have one fill, so each form of the kept fill
    // (converted or not) goes by itself, and so do the lines and the labels with another fill (`None`).
    let mut calls: Vec<(Option<Paint>, Vec<NodeId>)> = vec![(None, vec![])];
    for id in ids {
        let Some(stale) = stale_paints(doc, *id, &mut own) else { continue };
        let fill = match doc.node(*id).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) if !stale.runs.iter().any(|[fill, _]| *fill) => t.runs.first().map(|r| r.style.fill.clone()),
            _ => None,
        };
        match calls.iter_mut().find(|(with, _)| *with == fill) {
            Some((_, labels)) => labels.push(*id),
            None => calls.push((fill, vec![*id])),
        }
        // An overprint that `before` has as well is one the edit left alone.
        let (true, Some(now)) = (stale.rows.contains(&true) || stale.runs.as_flattened().contains(&true), doc.node(*id)) else { continue };
        let Some(was) = before.node_mut(*id) else { continue };
        for (fill, _) in [true, false].into_iter().zip(stale.rows).filter(|(_, stale)| *stale) {
            let top = |n: &Node| n.appearance.items.iter().rposition(|it| it.is_fill() == fill && it.visible());
            if let (Some(row), Some(at)) = (top(now).and_then(|i| now.appearance.items.get(i)), top(was))
                && let Some(kept) = was.appearance.items.get_mut(at)
            {
                *kept.overprint_mut() = row.overprint();
            }
        }
        let (NodeKind::Text(now), NodeKind::Text(was)) = (&now.kind, &mut was.kind) else { continue };
        for ((was, now), [fill, stroke]) in was.runs.iter_mut().zip(&now.runs).zip(&stale.runs) {
            if *fill {
                was.style.overprint_fill = now.style.overprint_fill;
            }
            if *stroke {
                was.style.overprint_stroke = now.style.overprint_stroke;
            }
        }
    }
    for (_, labels) in &calls {
        capture_label_changes(&before, doc, labels, false, None);
    }
    capture_label_overprint(doc, &top_overprint_changed(&before, doc, ids));
}

/// Would [`capture_label_object_opacity`] change what a graph keeps for labels `ids`? Reads the document without copying
/// it.
pub fn label_object_opacity_differs(doc: &Document, ids: &[NodeId]) -> bool {
    line_object_opacity_differs(doc, ids)
        || label_rows_of(doc, ids).into_iter().any(|(graph, role, rows)| {
            let Some(spec) = doc.node(graph).and_then(|n| n.extras().graph.as_deref()) else { return false };
            let slot = match role {
                Role::Value => &spec.label_styles.values_rows,
                Role::Category => &spec.label_styles.categories_rows,
                Role::Legend => &spec.label_styles.legend_rows,
            };
            *slot != kept_label_rows(slot, rows, Keep::Object)
        })
}

/// [`capture_label_rows`], [`capture_label_object_opacity`] or [`capture_label_kind_rows`], as `keep` says.
fn store_label_rows(doc: &mut Document, ids: &[NodeId], keep: Keep) -> bool {
    let mut changed = store_line_rows(doc, ids, keep);
    for (graph, role, rows) in label_rows_of(doc, ids) {
        let Some(spec) = doc.node_mut(graph).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        let slot = match role {
            Role::Value => &mut spec.label_styles.values_rows,
            Role::Category => &mut spec.label_styles.categories_rows,
            Role::Legend => &mut spec.label_styles.legend_rows,
        };
        let kept = kept_label_rows(slot, rows, keep);
        changed |= *slot != kept;
        *slot = kept;
    }
    changed
}

/// What a kind keeps (`slot`) after a label of it shows `rows`, of which `keep` says what is taken from the label.
fn kept_label_rows(
    slot: &Option<vectorcraft_doc::LabelRows>,
    rows: Option<vectorcraft_doc::LabelRows>,
    keep: Keep,
) -> Option<vectorcraft_doc::LabelRows> {
    let mut kept = keep_rows(slot.clone().unwrap_or_default(), rows.unwrap_or_default(), keep);
    if keep != Keep::Object {
        drop_unpainted_overprint(&mut kept.paint);
    }
    (kept != vectorcraft_doc::LabelRows::default()).then_some(kept)
}

/// The graph, kind and rows ([`label_rows`]) of the last label of each kind among `ids`.
fn label_rows_of(doc: &Document, ids: &[NodeId]) -> Vec<(NodeId, Role, Option<vectorcraft_doc::LabelRows>)> {
    // Graph labels are type: without type among `ids`, the graph's labels are not looked up.
    if !ids.iter().any(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))) {
        return vec![];
    }
    let mut own = HashMap::new();
    let mut picked: Vec<(NodeId, Role, Option<vectorcraft_doc::LabelRows>)> = vec![];
    for ((g, role), n) in ids.iter().rev().filter_map(|id| Some((graph_label_of(doc, *id, &mut own)?, doc.node(*id)?))) {
        if !picked.iter().any(|(pg, pr, _)| *pg == g && *pr == role) {
            picked.push((g, role, label_rows(n)));
        }
    }
    picked
}

/// Keep what an edit gave all of the text of graph labels `ids` for every label of their kind: `change`, when given (the
/// character attributes the edit applied to label `id`), on the kind's kept style, as [`capture_label_styles`] keeps a
/// character format, and `para`, when given, as the kind's paragraph attributes ([`capture_label_paragraphs`]).
/// Attributes the edit did not apply stay as the kind keeps them. Returns whether a kept style or set of attributes
/// changed.
pub fn capture_label_text(
    doc: &mut Document,
    ids: &[NodeId],
    change: Option<LabelTextChange>,
    para: Option<&vectorcraft_doc::ParaStyle>,
) -> Result<bool> {
    if (change.is_none() && para.is_none()) || !ids.iter().any(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))) {
        return Ok(false);
    }
    // The last label of each kind sets what the kind keeps.
    let labels = graph_labels(doc);
    let mut last: Vec<((NodeId, Role), NodeId)> = vec![];
    for id in ids.iter().rev() {
        if let Some(kind) = labels.get(id).filter(|k| !last.iter().any(|(l, _)| l == *k)) {
            last.push((*kind, *id));
        }
    }
    let mut changed = false;
    for ((graph, role), id) in last.iter().rev() {
        if let Some(change) = change {
            // It sets sizes along the graph's axes, as the graph keeps them ([`kept_label_characters`]).
            changed |= store_label_style(doc, *graph, *role, &|st| change(*id, st), true);
        }
        if let Some(para) = para {
            changed |= capture_label_paragraphs(doc, &[*id], &|p| {
                *p = para.clone();
                Ok(())
            })?;
        }
    }
    Ok(changed)
}

/// The character fill and stroke attributes a kind of graph label keeps when a recolor, Overprint Black, or a stroke or
/// gradient edit aimed at the characters, changes them on its labels ([`capture_label_changes`]). Each entry copies one
/// attribute from the first style to the second and returns whether they differed.
const RUN_PAINT: [fn(&CharStyle, &mut CharStyle) -> bool; 12] = [
    |a, b| keep(&a.fill, &mut b.fill),
    |a, b| keep(&a.stroke, &mut b.stroke),
    |a, b| keep(&a.stroke_width, &mut b.stroke_width),
    |a, b| keep(&a.stroke_cap, &mut b.stroke_cap),
    |a, b| keep(&a.stroke_join, &mut b.stroke_join),
    |a, b| keep(&a.stroke_miter_limit, &mut b.stroke_miter_limit),
    |a, b| keep(&a.stroke_dash, &mut b.stroke_dash),
    |a, b| keep(&a.stroke_align, &mut b.stroke_align),
    |a, b| keep(&a.overprint_fill, &mut b.overprint_fill),
    |a, b| keep(&a.overprint_stroke, &mut b.overprint_stroke),
    |a, b| keep(&a.fill_opacity, &mut b.fill_opacity),
    |a, b| keep(&a.stroke_opacity, &mut b.stroke_opacity),
];

/// The [`RUN_PAINT`] entries of the fill: its paint, its overprint and its opacity.
const RUN_FILL: [usize; 3] = [0, 8, 10];

/// Copy `from` to `to`. Returns whether they differed.
fn keep<T: Clone + PartialEq>(from: &T, to: &mut T) -> bool {
    let differs = from != to;
    if differs {
        to.clone_from(from);
    }
    differs
}

/// The [`RUN_PAINT`] attributes an edit changed on the characters of graph label `now` (`was`: the label before the
/// edit), as the label's style and the indexes of the changed entries. An attribute counts only when every character
/// of the label shows it alike, and those of the fill ([`RUN_FILL`]) only when `fill` is set. A placed gradient is kept
/// without its placement, so it fits each label it lands on. The stroke weight and dashes are kept as the label shows
/// them: the graph draws its labels again without the label's own scale.
fn run_paint_change(was: &Node, now: &Node, fill: bool) -> Option<(CharStyle, Vec<usize>)> {
    let (NodeKind::Text(was), NodeKind::Text(now)) = (&was.kind, &now.kind) else { return None };
    let first_now = &now.runs.first()?.style;
    // Changed: some character showed something else before the edit, whichever run it is in.
    let changed: Vec<usize> = RUN_PAINT
        .iter()
        .enumerate()
        .filter(|(i, copy)| {
            (fill || !RUN_FILL.contains(i))
                && now.runs.iter().all(|r| !copy(first_now, &mut r.style.clone()))
                && was.runs.iter().any(|r| copy(first_now, &mut r.style.clone()))
        })
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() {
        return None;
    }
    let mut style = first_now.clone();
    (style.fill, style.stroke) = (super::fitted_to_labels(&style.fill), super::fitted_to_labels(&style.stroke));
    // Character strokes are drawn in text space, scaled by the type's transform.
    let mut st = style.stroke_layer();
    super::scale_layer(&mut st, super::char_stroke_scale(now));
    style.set_stroke_layer(&st);
    Some((style, changed))
}

/// Does graph `g` pick the fill of its legend labels itself, white on a dark wedge and black on the others: a pie with
/// Legends in Wedges whose legend labels keep no fill of their own ([`GraphSpec::picks_legend_fill`])?
pub(super) fn picks_legend_fill(g: &GraphSpec) -> bool {
    g.picks_legend_fill()
}

/// The graph labels and graph lines among `roots` and inside them, for an edit that reaches them without naming them.
pub fn labels_in(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for id in roots {
        // A root that is a line, or the Axes group: found through its parents.
        if graph_line(doc, *id).is_some() {
            lines.push(*id);
        }
        let Some(root) = doc.node(*id) else { continue };
        if let Some(parent) = doc.parent_of(*id).and_then(|p| doc.node(p))
            && let Some(spec) = parent.extras().graph.as_deref()
        {
            lines.extend(root.children().into_iter().flatten().filter(|c| line_in(spec, root, c).is_some()).map(|c| c.id));
        }
        root.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                texts.push(n.id);
            }
            if let Some(spec) = n.extras().graph.as_deref() {
                for axes in n.children().into_iter().flatten() {
                    lines.extend(axes.children().into_iter().flatten().filter(|c| line_in(spec, axes, c).is_some()).map(|c| c.id));
                }
            }
        });
    }
    // Graph labels are type: without type among `roots`, the graph's labels are not looked up.
    if !texts.is_empty() {
        let labels = graph_labels(doc);
        texts.retain(|id| labels.contains_key(id));
    }
    texts.extend(lines.into_iter().filter(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }))));
    // Nested roots (a graph and one of its labels) reach a label twice.
    texts.sort_unstable();
    texts.dedup();
    texts
}

/// Keep for every label of their kind what an edit changed on graph labels `ids` (`before`: the document before the
/// edit): with `rows`, the object rows ([`capture_label_rows`]) of the labels whose rows changed, and the character fill
/// and stroke attributes ([`RUN_PAINT`]) that changed on all of a label's characters, on the kind's kept style. The
/// frontmost label of a kind sets what that kind keeps, whatever order `ids` are in. On a graph that colors its legend
/// labels itself ([`picks_legend_fill`]), their fill and its overprint are kept only when the legend labels among `ids`
/// end up with one fill and the edit named them: with `named`, only a legend label among `named` (an edit that reached
/// the others through the graph or a group leaves them the graph's black or white); without it, every label in `ids`. The
/// graph lines among `ids` whose rows changed keep what changed for every line of their kind ([`capture_line_changes`]), with or without
/// `rows`. Called inside the same edit, so they undo together. Returns whether what a graph keeps changed.
pub fn capture_label_changes(before: &Document, doc: &mut Document, ids: &[NodeId], rows: bool, named: Option<&[NodeId]>) -> bool {
    let lines = capture_line_changes(before, doc, ids);
    if !ids.iter().any(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))) {
        return lines;
    }
    let labels = graph_labels(doc);
    let mut picked: Vec<NodeId> = ids.iter().copied().filter(|id| labels.contains_key(id)).collect();
    // A later label's capture replaces an earlier one's: take them in paint order, each once.
    picked.sort_by_cached_key(|id| doc.index_path(*id));
    picked.dedup();
    let picks_fill = |graph: NodeId| doc.node(graph).and_then(|n| n.extras().graph.as_deref()).is_some_and(picks_legend_fill);
    // On a pie that colors its legend labels black or white by their wedge, a recolor of the whole pie flips them both
    // ways: their fill is kept only when every legend label the edit reached ends up with the same one.
    let mut wedge_fills: HashMap<NodeId, Vec<Paint>> = HashMap::new();
    for id in &picked {
        let (Some(&(graph, Role::Legend)), Some(NodeKind::Text(t))) = (labels.get(id), doc.node(*id).map(|n| &n.kind)) else { continue };
        if picks_fill(graph) {
            wedge_fills.entry(graph).or_default().extend(t.runs.iter().map(|r| r.style.fill.clone()));
        }
    }
    let one_fill = |graph: NodeId| wedge_fills.get(&graph).is_none_or(|f| f.windows(2).all(|w| w[0] == w[1]));
    let mut changed_rows = Vec::new();
    let mut characters = Vec::new();
    for (id, kind) in picked.iter().filter_map(|id| Some((*id, *labels.get(id)?))) {
        let (Some(was), Some(now)) = (before.node(id), doc.node(id)) else { continue };
        if rows && label_rows(was) != label_rows(now) {
            changed_rows.push(id);
        }
        let aimed = !wedge_fills.contains_key(&kind.0) || named.is_none_or(|n| n.contains(&id));
        let fill = kind.1 != Role::Legend || (one_fill(kind.0) && aimed);
        characters.extend(run_paint_change(was, now, fill).map(|change| (kind, change)));
    }
    let mut changed = capture_label_rows(doc, &changed_rows) | lines;
    for ((graph, role), (style, entries)) in &characters {
        changed |= store_label_style(
            doc,
            *graph,
            *role,
            &|st| {
                for i in entries {
                    if let Some(copy) = RUN_PAINT.get(*i) {
                        copy(style, st);
                    }
                }
            },
            true,
        );
    }
    changed
}

/// The graphs and kinds of label among `ids`, each once.
fn label_kinds(doc: &Document, ids: &[NodeId]) -> Vec<(NodeId, Role)> {
    if ids.is_empty() {
        return vec![];
    }
    kinds_among(&graph_labels(doc), ids)
}

/// [`label_kinds`] from the document's `labels` ([`graph_labels`]).
fn kinds_among(labels: &HashMap<NodeId, (NodeId, Role)>, ids: &[NodeId]) -> Vec<(NodeId, Role)> {
    let mut kinds: Vec<(NodeId, Role)> = ids.iter().filter_map(|id| labels.get(id).copied()).collect();
    kinds.sort_by_key(|(g, r)| (g.0, *r as u8));
    kinds.dedup();
    kinds
}

/// The generated labels among `ids` that are of the same graph and kind as one of `others`: a style kept for that kind
/// ([`capture_label_styles`]) goes to those of `others` too.
pub fn labels_of_the_kinds_of(doc: &Document, ids: &[NodeId], others: &HashSet<NodeId>) -> HashSet<NodeId> {
    if others.is_empty() {
        return HashSet::new();
    }
    let labels = graph_labels(doc);
    let kinds = kinds_among(&labels, &others.iter().copied().collect::<Vec<_>>());
    ids.iter().copied().filter(|id| labels.get(id).is_some_and(|kind| kinds.contains(kind))).collect()
}

/// Each of `ids` with both kinds of row (fill, then stroke), for [`capture_series_opacity`] after an
/// edit that replaces whole stacks.
pub fn both_kinds(ids: &[NodeId]) -> Vec<(NodeId, bool)> {
    ids.iter().flat_map(|id| [(*id, true), (*id, false)]).collect()
}

/// Each of `ids` with each kind of row (fill `true`, stroke `false`) whose topmost visible row overprints in only one of
/// `before` and `d` (no row counts as knocking out) and has paint in at least one of them, for
/// [`capture_series_overprint`]. The overprint of a row without paint is not kept, so a mark whose row has
/// paint only in `d` counts too when no path of its series had paint in that kind of row before.
pub fn top_overprint_changed(before: &vectorcraft_doc::Document, d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<(NodeId, bool)> {
    // Whether the row overprints, and whether it has paint.
    let top = |d: &vectorcraft_doc::Document, id: NodeId, fill: bool| {
        let row = d.node(id).and_then(|n| n.appearance.items.iter().rev().find(|it| it.is_fill() == fill && it.visible()));
        (row.is_some_and(vectorcraft_doc::AppearanceItem::overprint), row.is_some_and(|it| !it.paint().is_none()))
    };
    // Whether a series group had paint in that kind of row, looked up once per group.
    let mut series_painted: HashMap<(NodeId, bool), bool> = HashMap::new();
    let mut first_paint = |id: NodeId, fill: bool| {
        let Some(group) = before.parent_of(id).and_then(|p| before.node(p)).filter(|g| g.extras().series_index.is_some()) else { return false };
        let had = || group.children().into_iter().flatten().any(|n| top(before, n.id, fill).1);
        !*series_painted.entry((group.id, fill)).or_insert_with(had)
    };
    let mut changed = |id: NodeId, fill: bool| {
        let ((was, painted_before), (is, painted)) = (top(before, id, fill), top(d, id, fill));
        (was != is && (painted_before || painted)) || (painted && !painted_before && first_paint(id, fill))
    };
    both_kinds(ids).into_iter().filter(|(id, fill)| changed(*id, *fill)).collect()
}
