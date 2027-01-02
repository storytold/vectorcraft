use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::graph::graph_art_without_type as art_bounds;
use vectorcraft_doc::pattern::MaskScope;

use super::generate::{children_bounds, generate};
use super::labels::defaults_in_mode;
use super::{Affine, Document, EngineError, GraphKind, GraphSpec, Node, NodeId, Paint, Rect, Result};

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
    let mut masks = vectorcraft_doc::TransformedMasks::default();
    Cow::Owned(
        children
            .iter()
            .map(|c| {
                let mut c = (**c).clone();
                c.transform_with(a, false, &mut masks);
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
pub fn graphs_holding(d: &Document, ids: &[NodeId]) -> Vec<(NodeId, Option<Rect>, Option<Rect>)> {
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
    let mut seen = HashSet::new();
    for gid in found {
        if !seen.insert(gid) {
            continue;
        }
        let (art, whole) = d.node(gid).map_or((None, None), frame_bounds);
        out.push((gid, art, whole));
    }
    out
}

/// After an edit that changed the art of `graphs` (from [`graphs_holding`]) without moving them, set the bounds each
/// keeps so that its next redraw measures the same move or scale as it would have before the edit.
pub fn keep_placed(d: &mut Document, graphs: &[(NodeId, Option<Rect>, Option<Rect>)]) {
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
pub fn edit_graph_art(n: &mut Node, edit: impl FnOnce(&mut Node)) {
    let moved = measured(n).and_then(|(placed, now)| n.extras().graph.as_deref().and_then(|g| carried(g.rect, placed, now)));
    if let (Some(rect), Some(g)) = (moved, n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) {
        g.rect = rect;
    }
    edit(n);
    keep_bounds(n);
}

/// Make the bounds graph `n` keeps those of its art now.
fn keep_bounds(n: &mut Node) {
    let (art, whole) = frame_bounds(n);
    if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
        (g.placed, g.placed_art) = (whole, art);
    }
}

/// Give graph `n`, whose art was changed, the plot rect `rect` that its art now shows.
pub(super) fn put_plot(n: &mut Node, rect: Rect) {
    if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
        g.rect = rect;
    }
    keep_bounds(n);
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
pub fn regenerate(d: &mut Document, id: NodeId, mut spec: GraphSpec) -> Result<()> {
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
pub fn regenerate_detached(d: &mut Document, n: &mut Node) {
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

/// Set aside the empty stroke each series of `spec` keeps when `stored` drew the series without lines and `spec` draws it
/// with lines, so it has the line a new graph draws: the empty stroke says that its columns, areas or wedges have no
/// outline. The series gets the empty stroke back when it is drawn without lines again and keeps no other stroke. A
/// series drawn with lines before and after keeps its empty stroke, and so does one whose own line was given it and that
/// was drawn without lines in between ([`vectorcraft_doc::SeriesPaint::no_line`]).
pub fn draw_new_lines(stored: &GraphSpec, spec: &mut GraphSpec) {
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
pub fn drop_default_stroke_overprint(stored: &GraphSpec, spec: &mut GraphSpec) {
    let separated =
        |g: &GraphSpec, i: usize| matches!(g.series_kind(i), GraphKind::StackedColumn | GraphKind::StackedBar | GraphKind::Area | GraphKind::Pie);
    let changed: Vec<bool> = (0..spec.series_paints.len()).map(|i| separated(stored, i) != separated(spec, i)).collect();
    for (slot, changed) in spec.series_paints.iter_mut().zip(changed) {
        slot.stroke_overprint &= !(changed && slot.stroke.is_none());
    }
}
