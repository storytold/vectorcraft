//! Join to Open Path Ends, the `join` option of the Line Segment, Arc, Paintbrush and Pencil tools
//! (off by default): what is drawn from an end of an open path continues that path, and what is
//! drawn onto an end joins that path, or closes the path when the end is its other one. The ends
//! are those the Pen takes ([`crate::pen::open_end_at`]), within the Pen's reach. With the Line
//! Segment and Arc tools a click on an end holds it, and the next press places the other end.

use craft_geom::{BezPath, Point};
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_as_stored;
use vectorcraft_doc::{NodeId, Selection};

use crate::direct::Masks;
use crate::guides::DrawSnap;
use crate::pen;
use crate::{ContinuedEnd, Cursor, Overlay, ToolContext};

/// The key of the option.
pub(crate) const OPTION: &str = "join";

/// How near (document units) two points count as the same place, as `shape.line`'s `join` finds
/// the path end at a point.
const SAME: f64 = 1e-6;

/// An end of an open subpath: the path, the subpath, whether the end is its first anchor, and
/// where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PathEnd {
    /// The path that contains this end.
    pub id: NodeId,
    /// The index of the open subpath within the path.
    pub subpath: usize,
    /// Whether this end is the first anchor of the subpath.
    pub at_first: bool,
    /// The position of the anchor in document coordinates.
    pub at: Point,
}

impl PathEnd {
    /// This end as the `extend` and `connect` params of `path.freehand` name it, with its subpath
    /// unless it is the last open one, which they take without it.
    pub fn json(&self, cx: &ToolContext) -> Value {
        let last_open = || cx.doc.node(self.id)?.path_data()?.subpaths.iter().rposition(|sp| !sp.closed && !sp.anchors.is_empty());
        let mut v = json!({"id": self.id.0, "end": if self.at_first { "start" } else { "end" }});
        if last_open() != Some(self.subpath) {
            v["subpath"] = json!(self.subpath);
        }
        v
    }

    /// This end as [`crate::Tool::continued_end`] gives it, with the subpath's other end where it was
    /// before the drawing's previews.
    pub fn continued(&self, cx: &ToolContext) -> Option<ContinuedEnd> {
        let doc = cx.interaction_doc.unwrap_or(cx.doc);
        let anchors = &doc.node(self.id)?.path_data()?.subpaths.get(self.subpath)?.anchors;
        let other = if self.at_first { anchors.last() } else { anchors.first() }?.p;
        Some(ContinuedEnd { path: self.id, subpath: self.subpath, other })
    }

    /// The other end of the subpath; none for a subpath of one anchor, and for an end that a clipping
    /// mask hides.
    fn opposite(&self, cx: &ToolContext) -> Option<Point> {
        let anchors = &cx.doc.node(self.id)?.path_data()?.subpaths.get(self.subpath)?.anchors;
        let other = if self.at_first { anchors.last() } else { anchors.first() };
        other.filter(|_| anchors.len() > 1).map(|a| a.p).filter(|at| Masks::new(cx).show(self.id)(*at))
    }
}

/// The reach of a path end, the Pen's.
fn reach(cx: &ToolContext) -> f64 {
    cx.tol(5.0).max(cx.point_tol())
}

/// The path end the Pen takes at `p`: with nothing drawn from a path yet, the one it continues;
/// while the subpath `drawn` is drawn on, the one it joins. An end of a path that a blend draws
/// elsewhere or turned is passed over, also where that end is drawn in its place: what is added to
/// the path would be drawn turned too.
fn end_near(cx: &ToolContext, p: Point, drawn: Option<(NodeId, usize)>) -> Option<PathEnd> {
    let (id, subpath, at_first) = pen::open_end_where(cx, p, reach(cx), drawn, &|id| drawn_as_stored(cx.doc, id))?;
    let anchors = &cx.doc.node(id)?.path_data()?.subpaths.get(subpath)?.anchors;
    let at = if at_first { anchors.first() } else { anchors.last() }?.p;
    Some(PathEnd { id, subpath, at_first, at })
}

/// Whether `at` is on the line through `from` and `to`: a line that Shift keeps at a step lands on a
/// path end only where its direction stays the same.
pub(crate) fn in_line(from: Point, to: Point, at: Point) -> bool {
    let along = to - from;
    along.hypot() > 0.0 && (along.cross(at - from) / along.hypot()).abs() < SAME
}

/// The path end under the end of what is being drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Landing {
    /// The other end of the path being continued, at this point: the path closes.
    Closes(Point),
    /// An end of another path: the two are joined.
    Joins(PathEnd),
}

impl Landing {
    /// Where the end is.
    pub fn at(&self) -> Point {
        match self {
            Landing::Closes(at) => *at,
            Landing::Joins(end) => end.at,
        }
    }
}

/// The option and the path ends that the line, arc or stroke being drawn starts and ends on.
#[derive(Default)]
pub(crate) struct JoinEnds {
    /// The option.
    on: bool,
    /// The end the drawing continues.
    start: Option<PathEnd>,
    /// The end under the pointer.
    landing: Option<Landing>,
    /// The selection at the press: previews select what they draw, and ends of selected paths are
    /// taken first.
    selection: Selection,
    /// A click placed `start`, and the next press places the other end.
    held: bool,
    /// Where the hovering pointer puts the other end meanwhile.
    hover: Option<Point>,
}

impl JoinEnds {
    /// The other end of the path being continued, unless a clipping mask hides it.
    pub fn opposite(&self, cx: &ToolContext) -> Option<Point> {
        self.start?.opposite(cx)
    }

    /// Returns whether Join to Open Path Ends is on.
    pub fn on(&self) -> bool {
        self.on
    }

    /// Sets the option; off, it drops the ends found.
    pub fn set(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.clear();
        }
    }

    /// Drops the ends found.
    pub fn clear(&mut self) {
        self.start = None;
        self.landing = None;
        self.held = false;
        self.hover = None;
    }

    /// Drops the end under the pointer, and where a hovering pointer put the other end.
    pub fn leave(&mut self) {
        self.landing = None;
        self.hover = None;
    }

    /// The end the drawing continues.
    pub fn start(&self) -> Option<PathEnd> {
        self.start
    }

    /// The end held by a press or click, or the path the drawn line or arc joins.
    pub fn continued(&self, cx: &ToolContext, drawn: Option<(Point, Point)>) -> Option<ContinuedEnd> {
        let (start, end) = drawn.map_or((self.start, None), |(from, to)| self.named_ends(from, to));
        let mut continued = start.or(end)?.continued(cx)?;
        // A join that removes an earlier subpath shifts the continued subpath by one.
        if let (Some(start), Some(end), Some(before)) = (start, end, cx.interaction_doc)
            && start.id == end.id
            && end.subpath < start.subpath
            && cx.doc.node(start.id)?.path_data()?.subpaths.len() < before.node(start.id)?.path_data()?.subpaths.len()
        {
            continued.subpath -= 1;
        }
        Some(continued)
    }

    /// The end under the pointer.
    pub fn landing(&self) -> Option<Landing> {
        self.landing
    }

    /// A press at `raw`, which the snap puts at `snapped`: the path end it takes, which the drawing
    /// continues. None unless the press `places_start`, as when it places the center.
    pub fn press(&mut self, cx: &ToolContext, raw: Point, snapped: Point, places_start: bool) -> Option<PathEnd> {
        self.clear();
        if self.on {
            self.selection = cx.selection.clone();
            self.start = [raw, snapped].into_iter().filter(|_| places_start).find_map(|p| end_near(cx, p, None));
        }
        self.start
    }

    /// The path that a press at `raw` would continue ([`Self::press`]), by an end at the pointer or else
    /// where the last hover of `snap` put it.
    pub fn continues(&self, cx: &ToolContext, raw: Point, snap: &DrawSnap) -> Option<NodeId> {
        if !self.on {
            return None;
        }
        snap.end_places(cx, raw, reach(cx)).find_map(|p| end_near(cx, p, None)).map(|end| end.id)
    }

    /// The drawing continues `end`, which the tool found itself.
    pub fn continue_from(&mut self, end: PathEnd) {
        self.start = Some(end);
    }

    /// The path end that a drawing ending at `raw`, which the snap puts at `snapped`, takes there: the
    /// first that the tool `takes`, looked for at `raw` and then at `snapped`. `from` is where the
    /// drawing starts, when that can be the end it continues. The ends are those of the document
    /// before the drawing's previews.
    pub fn landing_at(
        &self,
        cx: &ToolContext,
        from: Option<Point>,
        (raw, snapped): (Point, Point),
        takes: impl Fn(&Landing) -> bool,
    ) -> Option<Landing> {
        if !self.on {
            return None;
        }
        let start = self.start.filter(|s| from.is_some_and(|from| from.distance(s.at) < SAME));
        let before = ToolContext { doc: cx.interaction_doc.unwrap_or(cx.doc), selection: &self.selection, ..*cx };
        let closing = start.and_then(|s| s.opposite(&before));
        let at = |p: Point| {
            let closes = closing.filter(|other| other.distance(p) <= reach(cx)).map(Landing::Closes).filter(&takes);
            closes.or_else(|| end_near(&before, p, start.map(|s| (s.id, s.subpath))).map(Landing::Joins).filter(&takes))
        };
        [raw, snapped].into_iter().find_map(at)
    }

    /// The drawing now ends at `raw`, which the snap puts at `snapped`: the path end it takes there
    /// ([`Self::landing_at`]), kept as the one under the pointer.
    pub fn land(&mut self, cx: &ToolContext, from: Option<Point>, ends: (Point, Point), takes: impl Fn(&Landing) -> bool) -> Option<Landing> {
        self.landing = self.landing_at(cx, from, ends, takes);
        self.landing
    }

    /// The path ends that a line or arc from `from` to `to` joins.
    fn named_ends(&self, from: Point, to: Point) -> (Option<PathEnd>, Option<PathEnd>) {
        if !self.on || from.distance(to) < SAME {
            return (None, None);
        }
        let start = self.start.filter(|s| s.at.distance(from) < SAME);
        let end = self.landing.filter(|l| l.at().distance(to) < SAME).and_then(|l| match l {
            // Only a path that is continued closes.
            Landing::Closes(at) => start.map(|s| PathEnd { at_first: !s.at_first, at, ..s }),
            Landing::Joins(end) => Some(end),
        });
        (start, end)
    }

    /// Names the path ends the preview joins, using their indices before the preview.
    pub fn name_ends(&self, cx: &ToolContext, from: Point, to: Point, params: &mut Value) {
        let (start, end) = self.named_ends(from, to);
        let before = ToolContext { doc: cx.interaction_doc.unwrap_or(cx.doc), ..*cx };
        for (key, end) in [("joinStart", start), ("joinEnd", end)] {
            if let Some(end) = end {
                params[OPTION] = json!(true);
                params[key] = end.json(&before);
            }
        }
    }

    /// A click placed the start: the next press places the other end.
    pub fn hold(&mut self) {
        self.held = self.start.is_some();
        self.leave();
    }

    /// The end a click placed, while the next press is to place the other one.
    pub fn held(&self) -> Option<Point> {
        self.start.filter(|_| self.held).map(|s| s.at)
    }

    /// The pointer hovers with a start held, and the other end would go to `p`.
    pub fn hover(&mut self, p: Point) {
        self.hover = Some(p);
    }

    /// While a start is held: a mark on it and, with the pointer over the canvas, `outline` of what
    /// the next press would draw from it to the pointer, dashed.
    pub fn held_overlays(&self, outline: impl FnOnce(Point, Point) -> BezPath) -> Vec<Overlay> {
        let Some(from) = self.held() else { return vec![] };
        let color = crate::draw2::FEEDBACK;
        let mark = Overlay::Anchor { p: from, color, filled: true, size: 6.0 };
        let line = self.hover.map(|to| Overlay::Path { path: outline(from, to), color, width: 1.0, dashed: true });
        line.into_iter().chain([mark]).collect()
    }

    /// The Pen's cursor for what a press at `p` or, while `drawing`, a release does with a path end.
    pub fn cursor(&self, cx: &ToolContext, p: Point, drawing: bool) -> Option<Cursor> {
        if !self.on {
            None
        } else if drawing {
            self.landing.map(|l| if matches!(l, Landing::Closes(_)) { Cursor::PenClose } else { Cursor::PenJoin })
        } else {
            end_near(cx, p, None).map(|_| Cursor::PenContinue)
        }
    }
}

#[cfg(test)]
mod tests;
