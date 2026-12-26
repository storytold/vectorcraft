use std::borrow::Cow;
use std::sync::Arc;

use vectorcraft_doc::graph::graph_art_without_type as art_bounds;
use vectorcraft_doc::pattern::MaskScope;

use super::axis::{MAX_TICK_MARKS, count_given, one_line};
use super::data::apply_data;
use super::generate::{calculated_axes, children_bounds, generate};
use super::labels::defaults_in_mode;
use super::series::{picked_series, reselect_series};
use super::{
    Affine, Document, EngineError, GraphKind, GraphSpec, Node, NodeId, Paint, Rect, Result, Session, TickLength, Value, ValueAxisSide, bad, f64_req,
    json, named_id, number_or, switch_or, text_param,
};

/// An axis bound `p` gives for `key`: `None` when left out, `Some(None)` for null (calculated from the data), or the
/// number. Any other value, such as `"10"`, is an error.
fn bound_param(p: &Value, key: &str, cmd: &str) -> Result<Option<Option<f64>>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v.as_f64().map(|x| Some(Some(x))).ok_or_else(|| bad(cmd, format!("`{key}` must be a number or null, not {v}"))),
    }
}

/// The transform from the page to the frame of graph `n`'s own axes ([`GraphSpec::axes`]), which turns and slants with
/// the graph: the plot rect and the bounds the graph keeps are in this frame, and its art is drawn square to it. The
/// identity for a graph square to the page.
pub(super) fn own_frame(n: &Node) -> Affine {
    n.extras().graph.as_deref().map_or(Affine::IDENTITY, |g| g.axes().inverse())
}

/// `children` placed by `a`, borrowed as they are when `a` is the identity.
fn placed_by(children: &[Arc<Node>], a: Affine) -> Cow<'_, [Arc<Node>]> {
    if a == Affine::IDENTITY {
        return Cow::Borrowed(children);
    }
    Cow::Owned(
        children
            .iter()
            .map(|c| {
                let mut c = (**c).clone();
                c.transform(a, false);
                Arc::new(c)
            })
            .collect(),
    )
}

/// The bounds of graph `n`'s art without type and of all its art, in the frame of its own axes ([`own_frame`]).
fn frame_bounds(n: &Node) -> (Option<Rect>, Option<Rect>) {
    let Some(c) = n.children() else { return (None, None) };
    let c = placed_by(c, own_frame(n));
    (art_bounds(&c), children_bounds(&c))
}

/// The bounds a redraw of graph `n` measures a move or scale on, as kept at the last generation and as they are now,
/// in the frame of its own axes ([`own_frame`]): those of its art without type ([`GraphSpec::placed_art`]), or those
/// of all its art when the graph keeps no such bounds with a width and a height. `None` when the art measured has no
/// width or no height now, or the graph keeps bounds of its art without type and has no such art now.
fn measured(n: &Node) -> Option<(Rect, Rect)> {
    let kept = n.extras().graph.as_deref()?;
    let c = placed_by(n.children()?, own_frame(n));
    let c = &c[..];
    let solid = |r: &Rect| r.width() > 1e-9 && r.height() > 1e-9;
    match kept.placed_art.filter(solid) {
        Some(placed) => art_bounds(c).filter(solid).map(|now| (placed, now)),
        None => kept.placed.zip(children_bounds(c).filter(solid)),
    }
}

/// `r` carried by the change from bounds `from` to bounds `to`: each edge stays at the same place relative to them.
/// `None` when `from` has no width or no height.
fn carried(r: Rect, from: Rect, to: Rect) -> Option<Rect> {
    if from.width() <= 1e-9 || from.height() <= 1e-9 {
        return None;
    }
    let (sx, sy) = (to.width() / from.width(), to.height() / from.height());
    Some(Rect::new(to.x0 + (r.x0 - from.x0) * sx, to.y0 + (r.y0 - from.y0) * sy, to.x0 + (r.x1 - from.x0) * sx, to.y0 + (r.y1 - from.y0) * sy))
}

/// The graphs holding objects `ids`, that are among them or that are inside them, each with the bounds of its art
/// without type and of all its art. Give them to [`keep_placed`] after an edit that changes a graph's art without
/// moving the graph.
pub(crate) fn graphs_holding(d: &Document, ids: &[NodeId]) -> Vec<(NodeId, Option<Rect>, Option<Rect>)> {
    let is_graph = |n: &Node| n.extras().graph.is_some();
    let mut found: Vec<NodeId> = vec![];
    for id in ids {
        let Some(chain) = d.ancestry(*id) else { continue };
        found.extend(chain.iter().rev().copied().find(|a| d.node(*a).is_some_and(is_graph)));
        if let Some(n) = d.node(*id) {
            n.walk(&mut |c| {
                if is_graph(c) {
                    found.push(c.id);
                }
            });
        }
    }
    let mut out: Vec<(NodeId, Option<Rect>, Option<Rect>)> = vec![];
    for gid in found {
        if out.iter().any(|(o, ..)| *o == gid) {
            continue;
        }
        let (art, whole) = d.node(gid).map_or((None, None), frame_bounds);
        out.push((gid, art, whole));
    }
    out
}

/// After an edit that changed the art of `graphs` (from [`graphs_holding`]) without moving them, set the bounds each
/// keeps so that its next redraw measures the same move or scale as it would have before the edit.
pub(crate) fn keep_placed(d: &mut Document, graphs: &[(NodeId, Option<Rect>, Option<Rect>)]) {
    for &(gid, art_was, whole_was) in graphs {
        let Some(n) = d.node(gid) else { continue };
        let (art_now, whole_now) = frame_bounds(n);
        let Some(spec) = d.node_mut(gid).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) else { continue };
        if let (Some(placed), Some(was), Some(now)) = (spec.placed_art, art_was, art_now) {
            spec.placed_art = carried(now, was, placed).or(spec.placed_art);
        }
        if let (Some(placed), Some(was), Some(now)) = (spec.placed, whole_was, whole_now) {
            spec.placed = carried(now, was, placed).or(spec.placed);
        }
    }
}

/// Let `edit` change the art of graph node `n` (a copy outside any document) without the next redraw reading the
/// change as a move or scale: the plot rect first takes any move or scale of the art since it was generated, as a
/// redraw measures it, and the bounds the graph keeps become those of the changed art (also for a graph that had none,
/// so a later move is followed).
pub(crate) fn edit_graph_art(n: &mut Node, edit: impl FnOnce(&mut Node)) {
    let moved = measured(n).and_then(|(placed, now)| n.extras().graph.as_deref().and_then(|g| carried(g.rect, placed, now)));
    if let (Some(rect), Some(g)) = (moved, n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) {
        g.rect = rect;
    }
    edit(n);
    let (art, whole) = frame_bounds(n);
    if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
        (g.placed, g.placed_art) = (whole, art);
    }
}

/// Where a redraw of graph `n` draws its art: the transform from the page to the frame of its own axes
/// ([`own_frame`]), their angle and slant, and the turn of its bounding box from them, which the new art's boxes take.
struct Frame {
    to_frame: Affine,
    angle: f64,
    shear: f64,
    box_turn: f64,
}

impl Frame {
    fn of(n: &Node) -> Self {
        let (angle, shear) = n.extras().graph.as_deref().map_or((0.0, 0.0), |g| (g.angle, g.shear));
        Self { to_frame: own_frame(n), angle, shear, box_turn: craft_geom::normalize_deg(n.bbox_angle - angle) }
    }
}

/// Fresh design patterns follow their artwork. Other graph patterns keep their page placement.
fn place_design_patterns(n: &mut Node, a: Affine, in_design: bool) {
    let in_design = in_design || n.extras().graph_design_art;
    if in_design {
        vectorcraft_doc::pattern::transform_pattern_paints(n, a);
        if let Some(generated) = n.extras_if_any().and_then(|e| e.generated.as_deref_mut()) {
            generated.pattern_transform = a * generated.pattern_transform;
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && (mask.linked || in_design)
    {
        place_design_patterns(Arc::make_mut(&mut mask.art), a, in_design);
    }
    if let Some(children) = n.children_mut() {
        for child in children {
            place_design_patterns(Arc::make_mut(child), a, in_design);
        }
    }
}

/// The art of a graph drawn again from `spec` (whose plot rect has taken any move or scale since the last generation,
/// [`carry_moves`]) in the frame of the graph's own axes, and turned and slanted with the graph onto the page, so a
/// rotated graph stays rotated and a sheared one sheared; the boxes of the new art stand at the graph's own box angle.
/// `spec` takes the frame's angle and slant, and its kept bounds become those of the new art in that frame. The default
/// colors it keeps become those of `d`'s color mode.
fn redrawn(d: &mut Document, spec: &mut GraphSpec, frame: &Frame) -> Vec<Arc<Node>> {
    (spec.angle, spec.shear) = (frame.angle, frame.shear);
    defaults_in_mode(spec, d.color_mode);
    let mut children = generate(d, spec);
    spec.placed = children_bounds(&children);
    spec.placed_art = art_bounds(&children);
    if frame.to_frame != Affine::IDENTITY || frame.box_turn != 0.0 {
        let to_page = frame.to_frame.inverse();
        for c in &mut children {
            let c = Arc::make_mut(c);
            MaskScope::GRAPH.transform(c, to_page, false);
            place_design_patterns(c, to_page, false);
            MaskScope::GRAPH.turn_boxes(c, frame.box_turn);
        }
    }
    if frame.shear != 0.0 {
        // A Repeater in a design follows a slant only along its grid's axes and does not come back from it as it was. The
        // next redraw measures the art taken back from the page, so the bounds kept are measured the same way.
        let art = placed_by(&children, frame.to_frame);
        spec.placed = children_bounds(&art);
        spec.placed_art = art_bounds(&art);
    }
    children
}

/// Regenerate graph `id` from `spec` (adjusting the plot rect for any move/scale since the last
/// generation, which is recorded in the spec's `placed_art` bounds, or `placed` in graphs saved without them).
pub(super) fn regenerate(d: &mut Document, id: NodeId, mut spec: GraphSpec) -> Result<()> {
    let n = d.node(id).ok_or(EngineError::NoNode(id))?;
    carry_moves(n, &mut spec);
    let frame = Frame::of(n);
    let children = redrawn(d, &mut spec, &frame);
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    if let Some(ch) = n.children_mut() {
        *ch = children;
    }
    n.extras_mut().graph = Some(Box::new(spec));
    Ok(())
}

/// [`regenerate`] graph `n` from its own spec, where `n` is outside `d`'s layers (in a symbol's art).
pub(super) fn regenerate_detached(d: &mut Document, n: &mut Node) {
    let Some(mut spec) = n.extras().graph.as_deref().cloned() else { return };
    carry_moves(n, &mut spec);
    let frame = Frame::of(n);
    let children = redrawn(d, &mut spec, &frame);
    if let Some(ch) = n.children_mut() {
        *ch = children;
    }
    n.extras_mut().graph = Some(Box::new(spec));
}

/// Adjust `spec`'s plot rect for any move or scale of graph `n` since its last generation.
fn carry_moves(n: &Node, spec: &mut GraphSpec) {
    if let Some((placed, now)) = measured(n)
        && placed.width() > 1e-9
        && placed.height() > 1e-9
        && (placed.x0 - now.x0).abs() + (placed.y0 - now.y0).abs() + (placed.x1 - now.x1).abs() + (placed.y1 - now.y1).abs() > 1e-6
    {
        let a = Affine::translate(now.origin().to_vec2())
            * Affine::scale_non_uniform(now.width() / placed.width(), now.height() / placed.height())
            * Affine::translate(-placed.origin().to_vec2());
        spec.rect = a.transform_rect_bbox(spec.rect);
    }
}

pub(super) fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.create";
    let kind = text_param(p, "type", C)?
        .map(|t| GraphKind::parse(t).ok_or_else(|| bad(C, format!("unknown graph type `{t}`"))))
        .transpose()?
        .unwrap_or_default();
    let (x, y) = (f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let (w, h) = (number_or(p, "width", 200.0, C)?.abs().max(1.0), number_or(p, "height", 150.0, C)?.abs().max(1.0));
    let mut spec = GraphSpec { kind, rect: Rect::new(x, y, x + w, y + h), ..GraphSpec::default() };
    if !apply_data(&mut spec, p, C)? {
        // Starter data so the new graph shows something (edit it with Object → Graph → Data…).
        spec.series = vec!["Series 1".into(), "Series 2".into()];
        spec.categories = vec!["A".into(), "B".into(), "C".into(), "D".into()];
        spec.rows = vec![vec![3.0, 2.0], vec![5.0, 4.0], vec![4.0, 6.0], vec![7.0, 5.0]];
    }
    let parent = s.doc()?.target_parent()?;
    let id = s.edit("Graph", |d, sel| {
        let gid = d.alloc_id();
        let mut g = Node::group(gid, vec![]);
        g.name = Some(format!("{} Graph", kind.label()));
        d.insert(parent, usize::MAX, g)?;
        regenerate(d, gid, spec)?;
        crate::cmd::intertwine::check_placed(d, &[gid], C)?;
        sel.set([gid]);
        Ok(gid)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The graph `id` names (or the graph containing it), else the selected graph (or the graph
/// containing the selection). Refused while an object of a dynamic symbol instance's art is
/// selected.
pub(super) fn target(s: &Session, p: &Value, cmd: &str) -> Result<NodeId> {
    let st = s.doc()?;
    let start = match named_id(p)? {
        Some(id) => vec![id],
        None => {
            crate::cmd::edit::refuse_symbol_part(s)?;
            st.selection.objects.clone()
        }
    };
    for id in start {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if st.doc.node(c).is_some_and(|n| n.extras().graph.is_some()) {
                return Ok(c);
            }
            cur = st.doc.parent_of(c);
        }
    }
    Err(bad(cmd, "select a graph"))
}

/// Whether a graph command can find a graph from the current selection.
pub fn has_graph_selection(s: &Session) -> bool {
    target(s, &Value::Null, "graph.setData").is_ok()
}

pub(super) fn spec_of(s: &Session, id: NodeId) -> Result<GraphSpec> {
    s.doc()?.doc.node(id).and_then(|n| n.extras().graph.as_deref().cloned()).ok_or(EngineError::NoNode(id))
}

/// What `graph.setType` without `id` or `seriesIndexes` acts on, for the Graph Type dialog.
pub struct GraphTypeSubject {
    /// The selected graph, or the graph that holds the selection.
    pub id: NodeId,
    /// The series picked in it with Group Selection, in order; empty when the type goes to the whole graph.
    pub series: Vec<usize>,
    /// The least value, the greatest and the number of divisions each value axis is drawn with while its tick values
    /// are calculated: the left (or only) axis, then the right axis' own scale (the left one's without Separate Scales).
    pub calculated: [(f64, f64, usize); 2],
}

/// The graph and series that `graph.setType {}` reads its options from, as [`GraphTypeSubject`]. An error without a
/// selected graph, as the command gives.
pub fn graph_type_subject(s: &Session) -> Result<GraphTypeSubject> {
    const C: &str = "graph.setType";
    let p = json!({});
    let id = target(s, &p, C)?;
    let spec = spec_of(s, id)?;
    let count = spec.rows.iter().map(Vec::len).max().unwrap_or(0).min(vectorcraft_doc::MAX_GRAPH_SERIES);
    Ok(GraphTypeSubject { id, series: picked_series(s, &p, id, count, C)?, calculated: calculated_axes(&spec) })
}

fn query_type_options(spec: &GraphSpec, count: usize, picked: &[usize]) -> Value {
    // With series picked, the type and value axis they share, so the dialog's OK keeps them.
    let kinds: Vec<GraphKind> = picked.iter().map(|i| spec.series_kind(*i)).collect();
    let kind = kinds.first().copied().filter(|k| kinds.iter().all(|x| x == k)).unwrap_or(spec.kind);
    // Series on both axes give no value axis (null), so OK leaves each where it is.
    let sides: Vec<bool> = picked.iter().map(|i| spec.right_series.binary_search(i).is_ok()).collect();
    let value_axis = match sides.first() {
        None => Some(spec.value_axis.id()),
        Some(r) if sides.iter().all(|x| x == r) => Some(if *r { "right" } else { "left" }),
        Some(_) => None,
    };
    let mut fields = json!({
        "type": kind.id(), "columnWidth": spec.column_width, "clusterWidth": spec.cluster_width, "legend": spec.legend,
        "markPoints": spec.mark_points, "connectPoints": spec.connect_points, "edgeToEdge": spec.edge_to_edge, "ticks": spec.ticks,
        "axisMin": spec.axis_min, "axisMax": spec.axis_max, "valueAxis": value_axis, "separateScales": spec.separate_scales,
        "rightTicks": spec.right_ticks, "rightAxisMin": spec.right_axis_min, "rightAxisMax": spec.right_axis_max,
        "tickLength": spec.tick_length.id(), "tickMarks": spec.tick_marks.clamp(1, MAX_TICK_MARKS), "rightTickLength": spec.right_tick_length.id(),
        "rightTickMarks": spec.right_tick_marks.clamp(1, MAX_TICK_MARKS), "categoryTickLength": spec.category_tick_length.id(),
        "categoryTickMarks": spec.category_tick_marks.clamp(1, MAX_TICK_MARKS), "ticksBetweenLabels": spec.ticks_between_labels,
        "prefix": one_line(&spec.prefix), "suffix": one_line(&spec.suffix), "rightPrefix": one_line(&spec.right_prefix),
        "rightSuffix": one_line(&spec.right_suffix), "dropShadow": spec.drop_shadow, "legendAcrossTop": spec.legend_across_top,
        "firstRowInFront": spec.first_row_in_front, "firstColumnInFront": spec.first_column_in_front, "filledLines": spec.filled_lines,
        "lineWidth": spec.filled_line_width(),
    });
    // Only the options this graph's types use: overlap order for columns and bars, filled lines for lines.
    let kinds: Vec<GraphKind> = (0..count.max(1)).map(|i| spec.series_kind(i)).collect();
    let has = |ks: &[GraphKind]| kinds.iter().any(|k| ks.contains(k));
    if let Some(o) = fields.as_object_mut() {
        if !has(&[GraphKind::Column, GraphKind::StackedColumn, GraphKind::Bar, GraphKind::StackedBar]) {
            o.remove("firstRowInFront");
            o.remove("firstColumnInFront");
        }
        if !has(&[GraphKind::Line, GraphKind::Scatter, GraphKind::Radar]) {
            o.remove("filledLines");
            o.remove("lineWidth");
        }
    }
    // Pie graphs: Legend, Position and Sort (their Legend stands for the legend checkbox).
    if let Some(o) = fields.as_object_mut().filter(|_| spec.kind == GraphKind::Pie) {
        o.remove("legend");
        o.insert(
            "pieLegend".into(),
            json!(if !spec.legend {
                "none"
            } else if spec.pie_legend_in_wedges {
                "wedges"
            } else {
                "standard"
            }),
        );
        o.insert("piePosition".into(), json!(spec.pie_position.id()));
        o.insert("pieSort".into(), json!(spec.pie_sort.id()));
    }
    fields
}

/// Set aside the empty stroke each series of `spec` keeps when `stored` drew the series without lines and `spec` draws it
/// with lines, so it has the line a new graph draws: the empty stroke says that its columns, areas or wedges have no
/// outline. The series gets the empty stroke back when it is drawn without lines again and keeps no other stroke. A
/// series drawn with lines before and after keeps its empty stroke, and so does one whose own line was given it and that
/// was drawn without lines in between ([`vectorcraft_doc::SeriesPaint::no_line`]).
fn draw_new_lines(stored: &GraphSpec, spec: &mut GraphSpec) {
    let lines = |g: &GraphSpec, i: usize| matches!(g.series_kind(i), GraphKind::Line | GraphKind::Scatter | GraphKind::Radar);
    let drawn: Vec<(bool, bool)> = (0..spec.series_paints.len()).map(|i| (lines(stored, i), lines(spec, i))).collect();
    for (slot, drawn) in spec.series_paints.iter_mut().zip(drawn) {
        let empty = slot.stroke.as_ref().is_some_and(Paint::is_none);
        match drawn {
            (false, true) if !std::mem::take(&mut slot.no_line) && empty => {
                (slot.stroke, slot.stroke_width, slot.stroke_style, slot.stroke_unit_box) = (None, None, None, false);
                slot.no_outline = true;
            }
            (true, false) => {
                slot.no_line = empty;
                if std::mem::take(&mut slot.no_outline) && slot.stroke.is_none() {
                    slot.stroke = Some(Paint::None);
                }
            }
            _ => {}
        }
    }
}

/// Drop the stroke overprint of each series of `spec` that keeps no stroke when only one of `stored` and `spec` draws the
/// series with a white separator, the default stroke of stacked segments, area bands and pie wedges: the overprint was set
/// on the default stroke of the other type, and a line's would make the separators vanish in print.
fn drop_default_stroke_overprint(stored: &GraphSpec, spec: &mut GraphSpec) {
    let separated =
        |g: &GraphSpec, i: usize| matches!(g.series_kind(i), GraphKind::StackedColumn | GraphKind::StackedBar | GraphKind::Area | GraphKind::Pie);
    let changed: Vec<bool> = (0..spec.series_paints.len()).map(|i| separated(stored, i) != separated(spec, i)).collect();
    for (slot, changed) in spec.series_paints.iter_mut().zip(changed) {
        slot.stroke_overprint &= !(changed && slot.stroke.is_none());
    }
}

pub(super) fn set_type(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.setType";
    let id = target(s, p, C)?;
    let mut spec = spec_of(s, id)?;
    let stored = spec.clone();
    // The series to retype: `seriesIndexes`, else, with no `id`, a selection made only of this graph's series (Group
    // Selection). Anything else selected, the graph itself for one, is the whole graph.
    let count = spec.rows.iter().map(Vec::len).max().unwrap_or(0).min(vectorcraft_doc::MAX_GRAPH_SERIES);
    // A file's list of right-axis series, kept to series the graph has, at most once each.
    spec.right_series.retain(|i| *i < count);
    spec.right_series.sort_unstable();
    spec.right_series.dedup();
    let (new_type, new_axis) = (text_param(p, "type", C)?, text_param(p, "valueAxis", C)?);
    if p.get("seriesIndexes").is_some() && new_type.is_none() && new_axis.is_none() {
        return Err(bad(C, "`seriesIndexes` needs a `type` or a `valueAxis`"));
    }
    let picked = picked_series(s, p, id, count, C)?;
    let keys = [
        "type",
        "seriesIndexes",
        "columnWidth",
        "clusterWidth",
        "legend",
        "markPoints",
        "connectPoints",
        "edgeToEdge",
        "ticks",
        "axisMin",
        "axisMax",
        "valueAxis",
        "separateScales",
        "rightTicks",
        "rightAxisMin",
        "rightAxisMax",
        "tickLength",
        "tickMarks",
        "rightTickLength",
        "rightTickMarks",
        "categoryTickLength",
        "categoryTickMarks",
        "ticksBetweenLabels",
        "prefix",
        "suffix",
        "rightPrefix",
        "rightSuffix",
        "dropShadow",
        "legendAcrossTop",
        "firstRowInFront",
        "firstColumnInFront",
        "filledLines",
        "lineWidth",
        "pieLegend",
        "piePosition",
        "pieSort",
    ];
    if !keys.iter().any(|k| p.get(*k).is_some()) {
        return Ok(query_type_options(&spec, count, &picked));
    }
    // Series picked with Group Selection stay selected through the regeneration (their groups are new nodes).
    let reselect: Vec<u32> = if p.get("seriesIndexes").is_none() { picked.iter().filter_map(|i| u32::try_from(*i).ok()).collect() } else { vec![] };
    if let Some(t) = new_type {
        let kind = GraphKind::parse(t).ok_or_else(|| bad(C, format!("unknown graph type `{t}`")))?;
        if picked.is_empty() {
            spec.kind = kind;
        } else {
            if !kind.combines_with(spec.kind) {
                return Err(bad(C, format!("a {} series can't go in a {} graph", kind.label(), spec.kind.label())));
            }
            spec.series_kinds.resize(count, None);
            for &i in &picked {
                if let Some(k) = spec.series_kinds.get_mut(i) {
                    *k = (kind != spec.kind).then_some(kind);
                }
            }
            while spec.series_kinds.last().is_some_and(Option::is_none) {
                spec.series_kinds.pop();
            }
        }
        if spec.kind != stored.kind || spec.series_kinds != stored.series_kinds {
            // The strokes the series keep are defaults of the type they were drawn in, which the redraw no longer sees.
            let mut drawn = stored.clone();
            defaults_in_mode(&mut drawn, s.doc()?.doc.color_mode);
            spec.series_paints = drawn.series_paints;
        }
        draw_new_lines(&stored, &mut spec);
        drop_default_stroke_overprint(&stored, &mut spec);
    }
    if let Some(v) = new_axis {
        let side = ValueAxisSide::parse(v).ok_or_else(|| bad(C, format!("unknown value axis `{v}` (left, right or both)")))?;
        if picked.is_empty() {
            spec.value_axis = side;
        } else {
            // A series goes on one axis.
            if side == ValueAxisSide::Both {
                return Err(bad(C, "a series goes on the left or the right value axis"));
            }
            spec.right_series.retain(|i| *i < count && !picked.contains(i));
            if side == ValueAxisSide::Right {
                spec.right_series.extend(&picked);
                spec.right_series.sort_unstable();
            }
        }
    }
    spec.separate_scales = switch_or(p, "separateScales", spec.separate_scales, C)?;
    for (key, slot) in [
        ("tickLength", &mut spec.tick_length),
        ("rightTickLength", &mut spec.right_tick_length),
        ("categoryTickLength", &mut spec.category_tick_length),
    ] {
        if let Some(v) = text_param(p, key, C)? {
            *slot = TickLength::parse(v).ok_or_else(|| bad(C, format!("unknown {key} `{v}` (none, short or full)")))?;
        }
    }
    for (key, slot) in
        [("tickMarks", &mut spec.tick_marks), ("rightTickMarks", &mut spec.right_tick_marks), ("categoryTickMarks", &mut spec.category_tick_marks)]
    {
        *slot = count_given(p, key, MAX_TICK_MARKS as u64, C)?.map_or(*slot, |n| n.max(1));
    }
    spec.ticks_between_labels = switch_or(p, "ticksBetweenLabels", spec.ticks_between_labels, C)?;
    if let Some(v) = text_param(p, "piePosition", C)? {
        spec.pie_position =
            vectorcraft_doc::PiePosition::parse(v).ok_or_else(|| bad(C, format!("unknown piePosition `{v}` (even, ratio or stacked)")))?;
    }
    if let Some(v) = text_param(p, "pieSort", C)? {
        spec.pie_sort = vectorcraft_doc::PieSort::parse(v).ok_or_else(|| bad(C, format!("unknown pieSort `{v}` (none, all or first)")))?;
    }
    for (key, slot) in
        [("prefix", &mut spec.prefix), ("suffix", &mut spec.suffix), ("rightPrefix", &mut spec.right_prefix), ("rightSuffix", &mut spec.right_suffix)]
    {
        if let Some(v) = text_param(p, key, C)? {
            // A label, not a paragraph: one line, at most MAX_AFFIX characters.
            *slot = one_line(v);
        }
    }
    spec.right_ticks = count_given(p, "rightTicks", 100, C)?.unwrap_or(spec.right_ticks);
    for (key, slot) in [
        ("rightAxisMin", &mut spec.right_axis_min),
        ("rightAxisMax", &mut spec.right_axis_max),
        ("axisMin", &mut spec.axis_min),
        ("axisMax", &mut spec.axis_max),
    ] {
        if let Some(v) = bound_param(p, key, C)? {
            *slot = v;
        }
    }
    spec.column_width = number_or(p, "columnWidth", spec.column_width, C)?.clamp(1.0, 1000.0);
    spec.cluster_width = number_or(p, "clusterWidth", spec.cluster_width, C)?.clamp(1.0, 1000.0);
    spec.legend = switch_or(p, "legend", spec.legend, C)?;
    spec.drop_shadow = switch_or(p, "dropShadow", spec.drop_shadow, C)?;
    spec.first_row_in_front = switch_or(p, "firstRowInFront", spec.first_row_in_front, C)?;
    spec.first_column_in_front = switch_or(p, "firstColumnInFront", spec.first_column_in_front, C)?;
    spec.filled_lines = switch_or(p, "filledLines", spec.filled_lines, C)?;
    if let Some(w) = crate::cmd::given(p, "lineWidth") {
        let w = w.as_f64().ok_or_else(|| bad(C, format!("`lineWidth` must be a number, not {w}")))?;
        let (min, max) = (vectorcraft_doc::MIN_FILLED_LINE_WIDTH, vectorcraft_doc::MAX_FILLED_LINE_WIDTH);
        if !(min..=max).contains(&w) {
            return Err(bad(C, format!("`lineWidth` must be from {min} to {max} pt, not {w}")));
        }
        // The default width is stored as no width.
        spec.line_width = (w != vectorcraft_doc::DEFAULT_FILLED_LINE_WIDTH).then_some(w);
    }
    spec.legend_across_top = switch_or(p, "legendAcrossTop", spec.legend_across_top, C)?;
    // After `legend`, which the Graph Type dialog sends too.
    if let Some(v) = text_param(p, "pieLegend", C)? {
        (spec.legend, spec.pie_legend_in_wedges) = match v.to_ascii_lowercase().as_str() {
            "none" => (false, false),
            "standard" => (true, false),
            "wedges" => (true, true),
            _ => return Err(bad(C, format!("unknown pieLegend `{v}` (none, standard or wedges)"))),
        };
    }
    spec.mark_points = switch_or(p, "markPoints", spec.mark_points, C)?;
    spec.connect_points = switch_or(p, "connectPoints", spec.connect_points, C)?;
    spec.edge_to_edge = switch_or(p, "edgeToEdge", spec.edge_to_edge, C)?;
    spec.ticks = count_given(p, "ticks", 100, C)?.unwrap_or(spec.ticks);
    // Options that leave the graph as it is record no step of history.
    if spec == stored {
        return Ok(json!({ "id": id.0 }));
    }
    let label = format!("{} Graph", spec.kind.label());
    s.edit("Graph Type", |d, sel| {
        regenerate(d, id, spec)?;
        if !reselect.is_empty() {
            reselect_series(d, sel, id, &reselect);
        }
        if let Some(n) = d.node_mut(id)
            && n.name.as_deref().is_some_and(|nm| nm.ends_with(" Graph"))
        {
            n.name = Some(label);
        }
        Ok(())
    })?;
    Ok(json!({ "id": id.0 }))
}
