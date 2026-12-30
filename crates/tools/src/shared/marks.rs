//! What the Shared Points tool draws on edges: a line along every edge that a press at the pointer acts on, and a
//! thicker one along the selected edges.

use std::sync::Arc;

use craft_geom::{BezPath, CubicBez, ParamCurve};
use vectorcraft_doc::hit::AncestorClips;
use vectorcraft_doc::{NodeId, SegmentRef};

use super::{curve_of, segments_with, shown_ranges, visible_split};
use crate::direct::Masks;
use crate::guides::HoverScope;
use crate::{Overlay, ToolContext, drawn};

/// How thick the edges under the pointer are drawn, in screen points. The outline of a selected path is a hairline.
const HOVER_WIDTH: f32 = 2.0;
/// How thick the selected edges are drawn.
const SELECTED_WIDTH: f32 = 3.5;

/// What a press on an edge does, which decides the edges of other paths that take part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EdgePress {
    /// It picks them all.
    Pick,
    /// It adds an anchor at this parameter of the pressed edge, also to a straight edge that lies on the pressed one for a part of the length
    /// and passes there.
    Add(f64),
    /// It deletes or straightens those with the same ends.
    Edit,
}

/// The edges a press at the pointer acts on: one of a path, and those of other paths that lie on it. Found once for as
/// long as the pointer stays on the edge and the document and its selection stay the same.
pub(crate) struct EdgeHover {
    edge: (NodeId, SegmentRef),
    press: EdgePress,
    revision: (u64, u64),
    scope: HoverScope,
    lines: Vec<EdgeLine>,
}

/// The line along an edge.
struct EdgeLine {
    id: NodeId,
    /// The part of the edge that clipping masks show.
    path: BezPath,
    curve: CubicBez,
    /// Whether it lies on the pressed one for a part of the length only.
    partly: bool,
    /// Whether it runs in the opposite direction from the pressed edge.
    reversed: bool,
    /// The masks that count for the path.
    clips: Option<Arc<AncestorClips>>,
}

impl EdgeHover {
    /// The edges at segment `edge.1` of path `edge.0`. `before` is what was found last.
    pub(crate) fn at(cx: &ToolContext, edge: (NodeId, SegmentRef), press: EdgePress, before: Option<Self>) -> Self {
        if let Some(same) = before.filter(|before| before.edge == edge && before.stands(cx)) {
            return Self { press, ..same };
        }
        let masks = Masks::new(cx);
        let others = segments_with(cx, edge.0, edge.1).into_iter().map(|s| (s.id, (s.subpath, s.segment), s.partly, s.reversed));
        let line = |(id, segment, partly, reversed): (NodeId, SegmentRef, bool, bool)| {
            let c = curve_of(cx, id, segment)?;
            let mut path = BezPath::new();
            for (from, to) in shown_ranges(&masks, id, c) {
                add(&mut path, c.subsegment(from..to));
            }
            Some(EdgeLine { id, path, curve: c, partly, reversed, clips: masks.around(id) })
        };
        let lines = std::iter::once((edge.0, edge.1, false, false)).chain(others).filter_map(line).collect();
        Self { edge, press, revision: cx.revision, scope: HoverScope::of(cx), lines }
    }

    /// Whether the press acts on the edge of `line`.
    fn takes(&self, line: &EdgeLine) -> bool {
        match self.press {
            EdgePress::Pick => true,
            EdgePress::Add(t) => self
                .lines
                .first()
                .is_some_and(|pressed| visible_split(line.curve, pressed.curve, t, line.partly, line.reversed, line.clips.as_deref()).is_some()),
            EdgePress::Edit => !line.partly,
        }
    }

    fn stands(&self, cx: &ToolContext) -> bool {
        self.revision == cx.revision && self.scope == HoverScope::of(cx)
    }

    /// The lines along the edges, each in its layer's color. None once the document, its selection or the view differ
    /// from those the edges were found in.
    pub(crate) fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.stands(cx) {
            return vec![];
        }
        self.lines.iter().filter(|line| self.takes(line)).map(|EdgeLine { id, path, .. }| line(cx, *id, path.clone(), HOVER_WIDTH)).collect()
    }
}

/// A line along the selected edges of each path, in its layer's color.
pub(crate) fn selected_edges(cx: &ToolContext) -> Vec<Overlay> {
    let edges = |(id, segments): (&NodeId, &std::collections::BTreeSet<SegmentRef>)| {
        let drawn = drawn::path(cx.doc, *id)?;
        let mut path = BezPath::new();
        for (si, seg) in segments {
            if let Some(sp) = drawn.subpaths.get(*si).filter(|sp| *seg < sp.segment_count()) {
                add(&mut path, sp.segment(*seg));
            }
        }
        (!path.is_empty()).then(|| line(cx, *id, path, SELECTED_WIDTH))
    };
    cx.selection.segments.iter().filter_map(edges).collect()
}

/// Adds `c` to `path` as a part of its own.
fn add(path: &mut BezPath, c: CubicBez) {
    path.move_to(c.p0);
    path.curve_to(c.p1, c.p2, c.p3);
}

fn line(cx: &ToolContext, id: NodeId, path: BezPath, width: f32) -> Overlay {
    Overlay::Path { path, color: cx.doc.layer_color(id), width, dashed: false }
}
