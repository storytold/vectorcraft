//! Line Segment family drag tools: Arc, Spiral, Rectangular Grid and Polar Grid.
//!
//! Drag draws (Shift = equal axes / square, Alt = from the centre for arc and grids, Space held
//! moves the shape being drawn); a click without dragging asks the UI for the options dialog. The
//! start point and the dragged corner snap to Smart Guides ([`DrawSnap`]), hovering too.
//! While dragging, ↑/↓ change the arc's slope, the spiral's segments, the grid rows or the
//! concentric dividers; ←/→ change grid columns / radial dividers. C switches the arc between open
//! and closed, and F switches its base between the X and Y axes. A spiral's outer end follows the
//! pointer, so dragging around the center turns the spiral. While a spiral is dragged out, Alt
//! and Ctrl/Cmd keep its inner end at the distance from the center on the first modified drag as
//! the outer end follows the pointer: Alt adds or removes whole winds of four segments, and
//! Ctrl/Cmd changes the decay.
//! On a grid, F and V lower and raise
//! the skew of the horizontal (rectangular) or radial (polar) dividers, and X and C lower and raise
//! that of the vertical or concentric ones.
//! Escape cancels the drag and puts back the options its keys and modifiers changed.
//!
//! With the Arc tool's `join` option on ([`crate::join_ends`]), an open arc drawn from an end of an open
//! path continues that path, and one drawn onto an end joins or closes it. A click on an end holds it: the
//! arc follows the pointer, and the next press places its other end (Escape drops it). An arc drawn from its
//! center (Alt) joins only where the pointer ends it, and one kept square with Shift only where it starts.

use craft_geom::{BezPath, PathData, Point, shapes};
use serde_json::{Value, json};

use crate::guides::{DrawSnap, Leave};
use crate::join_ends::{self, JoinEnds};
use crate::select::past_mark;
use crate::shape::{box_params, perspective_plane_shown, turned_box, turned_ends};
use crate::{Action, ContinuedEnd, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// How much ↑ or ↓ changes the arc's slope while it is dragged out.
const ARC_SLOPE_STEP: f64 = 10.0;

/// How much F, V, X or C changes a grid's divider skew (percent) while it is dragged out.
const GRID_SKEW_STEP: f64 = 10.0;

pub struct FamilyTool {
    id: &'static str,
    start: Option<Point>,
    last: Point,
    /// Where the pointer was at the last drag event, before snapping: the size label goes by it.
    raw: Point,
    mods: Mods,
    began: bool,
    pub closed: bool,
    length_x: f64,
    length_y: f64,
    reference: usize,
    base_along: &'static str,
    slope: f64,
    fill_arc: bool,
    pub decay: f64,
    pub segments: u32,
    pub clockwise: bool,
    /// The natural logarithm of the radius of the spiral's inner end, held while Alt or Ctrl/Cmd
    /// is down in a drag.
    spiral_end: Option<f64>,
    /// The segment count when Alt alone starts adjusting winds.
    spiral_alt_base: Option<u32>,
    /// The direction (degrees clockwise on the page from the x axis) of the drag's last pointer at
    /// least 0.01 pt from the center, 0 before there is one: the spiral's outer end turns to it.
    spiral_bearing: f64,
    /// Rows / concentric dividers.
    pub rows: u32,
    /// Columns / radial dividers.
    pub columns: u32,
    /// The grids' divider skews in percent: rows / concentric, then columns / radial.
    pub skew: [f64; 2],
    /// Rectangular Grid: the outside is one rectangle (else its four sides).
    pub frame: bool,
    /// Polar Grid: the ellipses pair up into compound paths.
    pub compound: bool,
    /// The grids take the current fill.
    pub fill: bool,
    /// The grids' Default Size (width, height): the size a click's dialog opens with (a drag sets
    /// its own). The Reference Point is `reference`.
    pub grid_size: (f64, f64),
    snap: DrawSnap,
    /// The Arc tool's Join to Open Path Ends, and the path ends the arc being drawn is on.
    join: JoinEnds,
    /// The options a drag's keys and modifiers change, as they were when the drag began: Escape
    /// puts them back.
    before_drag: Option<DragOptions>,
}

/// The options that keys and modifiers change while a shape is dragged out.
#[derive(Clone, Copy)]
struct DragOptions {
    slope: f64,
    closed: bool,
    base_along: &'static str,
    decay: f64,
    segments: u32,
    rows: u32,
    columns: u32,
    skew: [f64; 2],
}

impl FamilyTool {
    pub fn new(id: &str) -> Self {
        let id: &'static str = match id {
            "spiral" => "spiral",
            "rectangularGrid" => "rectangularGrid",
            "polarGrid" => "polarGrid",
            _ => "arc",
        };
        Self {
            id,
            start: None,
            last: Point::ZERO,
            raw: Point::ZERO,
            mods: Mods::default(),
            began: false,
            closed: false,
            length_x: 100.0,
            length_y: 100.0,
            reference: 0,
            base_along: "x",
            slope: 50.0,
            fill_arc: false,
            decay: 80.0,
            segments: 10,
            clockwise: true,
            spiral_end: None,
            spiral_alt_base: None,
            spiral_bearing: 0.0,
            rows: 5,
            columns: 5,
            skew: [0.0; 2],
            frame: true,
            compound: false,
            fill: false,
            grid_size: (100.0, 100.0),
            snap: DrawSnap::default(),
            join: JoinEnds::default(),
            before_drag: None,
        }
    }

    fn drag_options(&self) -> DragOptions {
        DragOptions {
            slope: self.slope,
            closed: self.closed,
            base_along: self.base_along,
            decay: self.decay,
            segments: self.segments,
            rows: self.rows,
            columns: self.columns,
            skew: self.skew,
        }
    }

    /// Put back the options a canceled drag changed.
    fn restore_drag_options(&mut self, o: DragOptions) {
        self.slope = o.slope;
        self.closed = o.closed;
        self.base_along = o.base_along;
        self.decay = o.decay;
        self.segments = o.segments;
        self.rows = o.rows;
        self.columns = o.columns;
        self.skew = o.skew;
    }

    fn label(&self) -> &'static str {
        match self.id {
            "spiral" => "Spiral",
            "rectangularGrid" => "Rectangular Grid",
            "polarGrid" => "Polar Grid",
            _ => "Arc",
        }
    }

    /// How the dragged point keeps to the start: a spiral's radius goes anywhere, the arc's and
    /// the grids' corner keeps to a diagonal with Shift (an arc's or a grid's square is taken along
    /// the Constrain Angle's axes instead when it turns them, [`Self::command_at`]).
    fn leave(&self, cx: &ToolContext, start: Point, m: Mods) -> Option<Leave> {
        let turned = craft_geom::constrain_axes(cx.constrain_angle).is_some();
        (self.id != "spiral").then(|| Leave::diagonal(start, m.shift && !turned))
    }

    /// The natural logarithm of the radius of the inner end of a spiral of outer radius `r` drawn
    /// with the tool's decay and segments (a logarithm, so that a low decay with many segments does
    /// not round to 0). The decay ratio is clamped to 0.05…0.9999 as `shapes::spiral` clamps it.
    fn spiral_inner_end_ln(&self, r: f64) -> f64 {
        r.ln() + f64::from(self.segments) / 4.0 * (self.decay / 100.0).clamp(0.05, 0.9999).ln()
    }

    /// Alt or Ctrl/Cmd in a spiral drag from `start` to `p`: the inner end keeps the distance from
    /// the center it had on the first modified drag while the outer end follows the pointer. With
    /// Ctrl/Cmd the decay changes to fit (within 5…99.99 %, the decays `shapes::spiral` draws);
    /// with Alt alone the count changes in whole winds of four segments from its Alt entry count
    /// (within 2…1000). Ctrl/Cmd takes precedence when both modifiers are held.
    /// The new values stay once the key is let go.
    fn hold_spiral_end(&mut self, start: Point, p: Point, m: Mods) {
        let r = p.distance(start).max(0.01);
        match (m.cmd || m.alt, self.spiral_end) {
            (true, None) => self.spiral_end = Some(self.spiral_inner_end_ln(r)),
            (false, Some(_)) => self.spiral_end = None,
            _ => {}
        }
        if m.alt && !m.cmd {
            self.spiral_alt_base.get_or_insert(self.segments);
        } else {
            self.spiral_alt_base = None;
        }
        let Some(end) = self.spiral_end.filter(|e| e.is_finite()) else { return };
        if m.cmd {
            let ratio = ((end - r.ln()) * 4.0 / f64::from(self.segments)).exp();
            if ratio.is_finite() {
                self.decay = (ratio * 100.0).clamp(5.0, 99.99);
            }
        } else {
            let fitted = (r.ln() - end) * 4.0 / -(self.decay / 100.0).clamp(0.05, 0.9999).ln();
            if fitted.is_finite() {
                let base = f64::from(self.spiral_alt_base.unwrap_or(self.segments));
                self.segments = (base + 4.0 * ((fitted - base) / 4.0).round()).clamp(2.0, 1000.0) as u32;
            }
        }
    }

    /// The direction (degrees clockwise on the page from the x axis) from a spiral's center `start`
    /// to the pointer `p`, or the last one when `p` is less than 0.01 pt from the center.
    fn spiral_bearing_to(&self, start: Point, p: Point) -> f64 {
        let d = p - start;
        if d.hypot() >= 0.01 { d.y.atan2(d.x).to_degrees() } else { self.spiral_bearing }
    }

    /// The skew a letter changes while a grid is dragged out, as an index into `skew`, and the
    /// direction: F lowers and V raises the skew of the horizontal dividers (a rectangular grid's
    /// rows) or the radial dividers (a polar grid's), X lowers and C raises that of the vertical
    /// dividers (columns) or the concentric dividers.
    fn grid_skew_key(&self, key: ToolKey) -> Option<(usize, f64)> {
        let (horizontal_or_radial, vertical_or_concentric) = match self.id {
            "rectangularGrid" => (0, 1),
            "polarGrid" => (1, 0),
            _ => return None,
        };
        match key {
            ToolKey::Letter('f') => Some((horizontal_or_radial, -1.0)),
            ToolKey::Letter('v') => Some((horizontal_or_radial, 1.0)),
            ToolKey::Letter('x') => Some((vertical_or_concentric, -1.0)),
            ToolKey::Letter('c') => Some((vertical_or_concentric, 1.0)),
            _ => None,
        }
    }

    /// A grid's options a drag draws with: its dividers, skews and switches (the Default Size and
    /// Reference Point are for a click's dialog).
    fn grid_options(&self) -> Value {
        if self.id == "polarGrid" {
            json!({
                "concentric": self.rows, "radial": self.columns, "concentricSkew": self.skew[0], "radialSkew": self.skew[1], "compound": self.compound, "fill": self.fill,
            })
        } else {
            json!({
                "rows": self.rows, "columns": self.columns, "rowSkew": self.skew[0], "columnSkew": self.skew[1], "frame": self.frame, "fill": self.fill,
            })
        }
    }

    /// The command for a drag from `start` to `p`.
    pub fn command(&self, start: Point, p: Point, m: Mods) -> (String, Value) {
        self.command_at(start, p, m, 0.0)
    }

    /// [`Self::command`] with General › Constrain Angle `base` (degrees, counter-clockwise): the
    /// arc and the grids are drawn along the x and y axes turned by it, as the rectangle is.
    pub fn command_at(&self, start: Point, p: Point, m: Mods, base: f64) -> (String, Value) {
        match self.id {
            // The spiral: its outer end at the pointer, turned about the center.
            "spiral" => {
                let r = p.distance(start).max(0.01);
                let mut params =
                    json!({"cx": start.x, "cy": start.y, "radius": r, "decay": self.decay, "segments": self.segments, "clockwise": self.clockwise});
                let rotation = self.spiral_bearing_to(start, p);
                if rotation != 0.0 {
                    params["rotation"] = json!(rotation);
                }
                ("shape.spiral".into(), params)
            }
            // The grids: the dragged box (along the Constrain Angle's axes) with the tool's options.
            "rectangularGrid" | "polarGrid" => {
                let mut params = self.grid_options();
                if let (Some(o), Value::Object(b)) = (params.as_object_mut(), box_params(start, p, m, base)) {
                    o.extend(b);
                }
                (format!("shape.{}", self.id), params)
            }
            // The arc: from the start (or, with Alt, the point opposite the second end across the
            // start) to the pointer (with Shift, the square's corner), in the drag's direction,
            // along the Constrain Angle's axes. The first end is turned out onto the page and the
            // second keeps its offset from it upright; the arc turns about the first end, which
            // puts the second on the pointer or the square's corner.
            _ => {
                let ((a, b), axes) = turned_ends(start, p, m, base);
                let first = axes.map_or(a, |x| x * a);
                let second = first + (b - a);
                let mut params = json!({
                    "x1": first.x,
                    "y1": first.y,
                    "x2": second.x,
                    "y2": second.y,
                    "baseAlong": self.base_along,
                    "slope": self.slope,
                    "closed": self.closed,
                    "fillArc": self.fill_arc,
                });
                if let Some(rotation) = axes.and_then(|_| craft_geom::constrain_rotation(base)) {
                    params["rotation"] = json!(rotation);
                }
                ("shape.arc".into(), params)
            }
        }
    }

    /// Whether the arc being drawn can join open paths: an open arc, off the perspective grid's planes.
    fn can_join(&self, cx: &ToolContext) -> bool {
        self.id == "arc" && self.join.on() && !self.closed && !perspective_plane_shown(cx)
    }

    /// Where an arc from `s` ends with the pointer at `raw`, which the snap puts at `snapped`: on the path
    /// end there, if the arc joins it.
    fn land(&mut self, cx: &ToolContext, s: Point, (raw, snapped): (Point, Point), m: Mods) -> Point {
        self.join.leave();
        if !self.can_join(cx) || m.shift || m.space {
            return snapped;
        }
        match self.join.land(cx, (!m.alt).then_some(s), (raw, snapped), |_| true) {
            Some(landing) => {
                self.snap.clear();
                landing.at()
            }
            None => snapped,
        }
    }

    /// The preview of what a drag from `s` to `p` draws, an arc joined to the path ends it is on.
    fn preview(&self, cx: &ToolContext, s: Point, p: Point, m: Mods) -> Action {
        let (c, mut v) = self.command_at(s, p, m, cx.constrain_angle);
        if self.can_join(cx) {
            let (a, b) = arc_ends_on_page(s, p, m, cx.constrain_angle);
            self.join.name_ends(cx, a, b, &mut v);
        }
        Action::Preview(c, v)
    }

    /// The open arc that a drag from `s` to `p` draws.
    fn arc_outline(&self, cx: &ToolContext, s: Point, p: Point) -> BezPath {
        let ((a, b), axes) = turned_ends(s, p, self.mods, cx.constrain_angle);
        let (a, b) = if self.base_along == "y" { (b, a) } else { (a, b) };
        let mut path = shapes::arc(a, b, self.slope, false, true);
        if cx.ease_arc_ends {
            ease_arc_ends(&mut path, self.slope);
        }
        axes.map_or_else(|| path.to_bezpath(), |x| path.transformed(x).to_bezpath())
    }

    /// The pointer hovers with a path end held: the arc from it to the pointer shows.
    fn hover_from(&mut self, cx: &ToolContext, from: Point, ev: &PointerEvent) {
        self.mods = ev.mods;
        let snapped = self.snap.hover(cx, ev.pos, &[], self.leave(cx, from, ev.mods).as_ref());
        let p = self.land(cx, from, (ev.pos, snapped), ev.mods);
        self.join.hover(p);
    }

    /// The path end held by a click, while the arc can still join it.
    fn held(&self, cx: &ToolContext) -> Option<Point> {
        self.join.held().filter(|_| self.can_join(cx))
    }

    /// Where a press at `ev` starts what it draws: on the path end held, on the one it lands on, or where it
    /// snaps. True when the end was held, so the press places the arc's other end.
    fn press_start(&mut self, cx: &ToolContext, ev: &PointerEvent) -> (Point, bool) {
        if let Some(from) = self.held(cx) {
            return (from, true);
        }
        let p = self.snap.press(cx, ev.pos, &[], None);
        let end = if self.can_join(cx) {
            // With Alt the press places the arc's center.
            self.join.press(cx, ev.pos, p, !ev.mods.alt)
        } else {
            self.join.clear();
            None
        };
        (end.map_or(p, |e| e.at), false)
    }
}

/// Ease Arc Ends Toward the Chord: turns the arc segment of `path` (its first subpath's
/// first segment, as [`shapes::arc`] builds it, run either way) into its quarter ellipse (the arc
/// at a slope of ±100) blended with the straight chord between its ends, the chord weighted by
/// `1 − |slope| / 100`. `path` already holds the quarter ellipse's share, so each handle moves along the
/// chord by the chord's weight times a third of the chord, so an end leaves between its base axis and the
/// chord. At a slope of ±100 (a quarter ellipse) and at 0 (the straight chord) the path is left
/// as it is, and so is a closed arc: its ends are corners where the arc meets its straight sides,
/// and easing them could narrow those corners into miter spikes. `shape.arc`, Arc Segment Tool
/// Options' picture and the arc shown from a held path end call it, so all three show the same arc.
pub fn ease_arc_ends(path: &mut PathData, slope: f64) {
    let chord_share = 1.0 - slope.abs() / 100.0;
    if !(chord_share > 0.0 && chord_share < 1.0) {
        return;
    }
    let Some(anchors) = path.subpaths.first_mut().filter(|sp| !sp.closed).map(|sp| &mut sp.anchors).filter(|a| a.len() >= 2) else {
        return;
    };
    let third = (anchors[1].p - anchors[0].p) / 3.0 * chord_share;
    anchors[0].h_out += third;
    anchors[1].h_in -= third;
}

/// The arc's endpoints in document coordinates.
fn arc_ends_on_page(start: Point, end: Point, mods: Mods, angle: f64) -> (Point, Point) {
    let ((a, b), axes) = turned_ends(start, end, mods, angle);
    axes.map_or((a, b), |axes| (axes * a, axes * b))
}

impl Tool for FamilyTool {
    fn id(&self) -> &'static str {
        self.id
    }
    /// A drag, or a path end held for the next press.
    fn busy(&self) -> bool {
        self.start.is_some() || self.join.held().is_some()
    }
    /// The path end the arc holds or joins.
    fn continued_end(&self, cx: &ToolContext) -> Option<ContinuedEnd> {
        if !self.can_join(cx) {
            return None;
        }
        let drawn = self.start.filter(|_| self.began).map(|start| arc_ends_on_page(start, self.last, self.mods, cx.constrain_angle));
        self.join.continued(cx, drawn)
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move => {
                match self.held(cx) {
                    Some(from) => self.hover_from(cx, from, ev),
                    None => {
                        self.snap.hover(cx, ev.pos, &[], None);
                    }
                }
                vec![]
            }
            PointerKind::Down => {
                let (p, from_held) = self.press_start(cx, ev);
                self.start = Some(p);
                self.last = p;
                self.began = false;
                self.spiral_end = None;
                self.spiral_alt_base = None;
                self.spiral_bearing = 0.0;
                self.before_drag = None;
                // The press after a click on a path end places the arc's other end.
                if from_held { self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, ..*ev }) } else { vec![] }
            }
            PointerKind::Drag => {
                let Some(mut s) = self.start else { return vec![] };
                self.raw = ev.pos;
                let snapped = self.snap.drag(cx, ev.pos, self.leave(cx, s, ev.mods).as_ref());
                let pos = self.land(cx, s, (ev.pos, snapped), ev.mods);
                let ev = &PointerEvent { pos, ..*ev };
                crate::shape::space_moves(&mut s, &mut self.last, ev, self.began);
                self.start = Some(s);
                self.mods = ev.mods;
                let mut out = vec![];
                if !self.began {
                    if ev.pos.distance(s) < cx.tol(2.0) {
                        return out;
                    }
                    self.began = true;
                    self.before_drag = Some(self.drag_options());
                    out.push(Action::Begin(self.label().into()));
                }
                if self.id == "spiral" {
                    self.hold_spiral_end(s, ev.pos, ev.mods);
                    self.spiral_bearing = self.spiral_bearing_to(s, ev.pos);
                }
                out.push(self.preview(cx, s, ev.pos, ev.mods));
                out
            }
            PointerKind::Up => {
                let Some(s) = self.start.take() else { return vec![] };
                self.snap.clear();
                self.spiral_end = None;
                self.spiral_alt_base = None;
                self.before_drag = None;
                if std::mem::take(&mut self.began) {
                    self.join.clear();
                    vec![Action::Commit]
                } else if self.can_join(cx) && self.join.start().is_some() && !ev.mods.alt {
                    self.join.hold();
                    vec![]
                } else {
                    self.join.clear();
                    vec![Action::Dialog(self.id.into(), json!({"x": s.x, "y": s.y}))]
                }
            }
            _ => vec![],
        }
    }
    fn key(&mut self, cx: &ToolContext, key: ToolKey, _m: Mods) -> Vec<Action> {
        // Escape drops a path end held by a click, or pressed and not yet dragged from.
        if key == ToolKey::Escape && !self.began && self.join.start().is_some() {
            self.start = None;
            self.join.clear();
            self.snap.clear();
            return vec![];
        }
        let Some(s) = self.start.filter(|_| self.began) else { return vec![] };
        let could_join = self.can_join(cx);
        let changed = match (self.id, key) {
            ("arc", ToolKey::Up) => {
                self.slope = (self.slope + ARC_SLOPE_STEP).min(100.0);
                true
            }
            ("arc", ToolKey::Down) => {
                self.slope = (self.slope - ARC_SLOPE_STEP).max(-100.0);
                true
            }
            ("arc", ToolKey::Letter('c')) => {
                self.closed = !self.closed;
                true
            }
            ("arc", ToolKey::Letter('f')) => {
                self.base_along = if self.base_along == "y" { "x" } else { "y" };
                true
            }
            ("spiral", ToolKey::Up) => {
                self.segments = (self.segments + 1).min(1000);
                true
            }
            ("spiral", ToolKey::Down) => {
                self.segments = self.segments.saturating_sub(1).max(2);
                true
            }
            ("rectangularGrid" | "polarGrid", ToolKey::Up) => {
                self.rows = (self.rows + 1).min(999);
                true
            }
            ("rectangularGrid" | "polarGrid", ToolKey::Down) => {
                self.rows = self.rows.saturating_sub(1);
                true
            }
            ("rectangularGrid" | "polarGrid", ToolKey::Right) => {
                self.columns = (self.columns + 1).min(999);
                true
            }
            ("rectangularGrid" | "polarGrid", ToolKey::Left) => {
                self.columns = self.columns.saturating_sub(1);
                true
            }
            ("rectangularGrid" | "polarGrid", ToolKey::Letter(_)) => match self.grid_skew_key(key) {
                Some((i, sign)) => {
                    let max = craft_geom::shapes::GRID_SKEW_MAX;
                    self.skew[i] = (self.skew[i] + sign * GRID_SKEW_STEP).clamp(-max, max);
                    true
                }
                None => false,
            },
            _ => false,
        };
        if changed {
            if could_join != self.can_join(cx) {
                let snapped = self.snap.drag(cx, self.raw, self.leave(cx, s, self.mods).as_ref());
                self.last = self.land(cx, s, (self.raw, snapped), self.mods);
            }
            // An arrow with Alt or Ctrl/Cmd still held: the held inner end moves with the new segment count.
            if self.spiral_end.is_some() {
                self.spiral_end = Some(self.spiral_inner_end_ln(self.last.distance(s).max(0.01)));
                self.spiral_alt_base = (self.mods.alt && !self.mods.cmd).then_some(self.segments);
            }
            vec![self.preview(cx, s, self.last, self.mods)]
        } else if key == ToolKey::Escape {
            self.start = None;
            self.began = false;
            self.join.clear();
            self.spiral_end = None;
            self.spiral_alt_base = None;
            if let Some(o) = self.before_drag.take() {
                self.restore_drag_options(o);
            }
            self.snap.clear();
            vec![Action::Cancel]
        } else {
            vec![]
        }
    }
    /// The Arc tool takes C and F while an arc is dragged out: C switches it between open and closed, and F switches its base axis.
    /// The grid tools take F, V, X and C while a grid is dragged out, for its divider skews.
    /// A path end held by a click takes Escape.
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        if self.join.held().is_some() && key == ToolKey::Escape {
            return true;
        }
        self.began
            && self.start.is_some()
            && match self.id {
                "arc" => matches!(key, ToolKey::Letter('c' | 'f')),
                _ => self.grid_skew_key(key).is_some(),
            }
    }
    /// A path end held by a click: Escape drops it.
    fn ends_on_escape(&self, _cx: &ToolContext) -> bool {
        self.join.held().is_some()
    }
    /// None during a press, and with a path end held: the point that ends the arc can lie away from the
    /// snapped one.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<crate::HoverTarget> {
        if self.busy() {
            return None;
        }
        let end = if self.can_join(cx) && !mods.alt { self.join.continues(cx, p, &self.snap) } else { None };
        end.map(crate::HoverTarget::object).or_else(|| self.snap.hover_object(cx, p))
    }
    /// The pointer left the canvas: the Smart Guide of the hover and the arc from a held path end go.
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.snap.clear();
        if self.start.is_none() {
            self.join.leave();
        }
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.join.clear();
        vec![]
    }
    /// An edit, Undo or Redo made outside the tool, or another document, drops the path ends found.
    fn history_moved(&mut self) {
        self.join.clear();
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = self.snap.guides().to_vec();
        if self.start.is_none() && self.held(cx).is_some() {
            o.extend(self.join.held_overlays(|from, to| self.arc_outline(cx, from, to)));
        }
        if let Some(s) = self.start.filter(|_| self.began && cx.measurement_labels) {
            // The size as drawn (from the centre with Alt, square with Shift).
            // An arc's or a grid's along the Constrain Angle's axes, as it is drawn.
            let r = turned_box(s, self.last, self.mods, cx.constrain_angle).0;
            let (w, h) = if self.id == "spiral" { ((self.last - s).x.abs(), (self.last - s).y.abs()) } else { (r.width(), r.height()) };
            o.push(Overlay::Measure { p: past_mark(cx, self.raw), text: cx.size_label(w, h) });
        }
        o
    }
    /// Over an end of an open path that the arc continues, joins or closes, the Pen's cursor for it.
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        let drawing = self.start.is_some() || self.held(cx).is_some();
        if self.can_join(cx)
            && (drawing || !m.alt)
            && let Some(cursor) = self.join.cursor(cx, p, drawing)
        {
            return cursor;
        }
        match self.id {
            "arc" => Cursor::Arc,
            "spiral" => Cursor::Spiral,
            "rectangularGrid" => Cursor::RectangularGrid,
            "polarGrid" => Cursor::PolarGrid,
            // No tool of the family is without a mark today.
            _ => Cursor::Crosshair,
        }
    }
    fn options(&self) -> Value {
        match self.id {
            "spiral" => json!({"decay": self.decay, "segments": self.segments, "clockwise": self.clockwise}),
            "rectangularGrid" | "polarGrid" => {
                let mut o = self.grid_options();
                o["width"] = json!(self.grid_size.0);
                o["height"] = json!(self.grid_size.1);
                o["reference"] = json!(self.reference);
                o
            }
            _ => json!({
                "closed": self.closed,
                "lengthX": self.length_x,
                "lengthY": self.length_y,
                "reference": self.reference,
                "baseAlong": self.base_along,
                "slope": self.slope,
                "fillArc": self.fill_arc,
                "join": self.join.on(),
            }),
        }
    }
    fn set_option(&mut self, key: &str, v: &Value) {
        match key {
            "closed" => self.closed = v.as_bool().unwrap_or(self.closed),
            "lengthX" => self.length_x = arc_length(v, self.length_x),
            "lengthY" => self.length_y = arc_length(v, self.length_y),
            "reference" => self.reference = v.as_u64().unwrap_or(self.reference as u64).min(8) as usize,
            "baseAlong" => self.base_along = base_axis(v).unwrap_or(self.base_along),
            "slope" => self.slope = v.as_f64().filter(|n| n.is_finite()).map_or(self.slope, |n| n.clamp(-100.0, 100.0)),
            "fillArc" => self.fill_arc = v.as_bool().unwrap_or(self.fill_arc),
            join_ends::OPTION => self.join.set(v.as_bool().unwrap_or(self.join.on())),
            // Report and persist the decay that shapes::spiral can actually draw.
            "decay" => self.decay = v.as_f64().unwrap_or(self.decay).clamp(5.0, 99.99),
            // A count that is not a whole number (a string, a fraction, a negative) keeps the current count.
            "segments" => self.segments = v.as_u64().map_or(self.segments, |n| n.clamp(2, 1000) as u32),
            "clockwise" => self.clockwise = v.as_bool().unwrap_or(self.clockwise),
            "rows" | "concentric" => self.rows = v.as_u64().map_or(self.rows, |n| n.min(999) as u32),
            "columns" | "radial" => self.columns = v.as_u64().map_or(self.columns, |n| n.min(999) as u32),
            "rowSkew" | "concentricSkew" => self.skew[0] = grid_skew(v, self.skew[0]),
            "columnSkew" | "radialSkew" => self.skew[1] = grid_skew(v, self.skew[1]),
            "frame" => self.frame = v.as_bool().unwrap_or(self.frame),
            "compound" => self.compound = v.as_bool().unwrap_or(self.compound),
            "fill" => self.fill = v.as_bool().unwrap_or(self.fill),
            "width" => self.grid_size.0 = grid_length(v, self.grid_size.0),
            "height" => self.grid_size.1 = grid_length(v, self.grid_size.1),
            _ => {}
        }
        // An option set while a shape is dragged out stays when Escape cancels the drag; a value
        // the match above ignores leaves the drag's starting value as it was.
        if let Some(b) = self.before_drag.as_mut() {
            let finite = v.as_f64().is_some_and(f64::is_finite);
            let whole = v.as_u64().is_some();
            match key {
                "slope" if finite => b.slope = self.slope,
                "closed" if v.is_boolean() => b.closed = self.closed,
                "baseAlong" if base_axis(v).is_some() => b.base_along = self.base_along,
                "decay" if v.as_f64().is_some() => b.decay = self.decay,
                "segments" if whole => b.segments = self.segments,
                "rows" | "concentric" if whole => b.rows = self.rows,
                "columns" | "radial" if whole => b.columns = self.columns,
                "rowSkew" | "concentricSkew" if finite => b.skew[0] = self.skew[0],
                "columnSkew" | "radialSkew" if finite => b.skew[1] = self.skew[1],
                _ => {}
            }
        }
    }
    /// The options the tool shows ([`Self::options`]): those of the arc, the spiral or the grid.
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        use crate::option_check as c;
        if self.options().get(key).is_none() {
            return Err(c::unknown(key));
        }
        let skew = craft_geom::shapes::GRID_SKEW_MAX;
        match key {
            "lengthX" | "lengthY" => c::number(key, v, 1e-9, 1e6),
            "width" | "height" => c::positive(key, v, 1e6),
            "reference" => c::whole(key, v, 0, 8),
            "baseAlong" => c::one_of(key, v, &["x", "y", "X", "Y"]),
            "slope" => c::number(key, v, -100.0, 100.0),
            "decay" => c::number(key, v, 5.0, 99.99),
            "segments" => c::whole(key, v, 2, 1000),
            "rows" | "concentric" | "columns" | "radial" => c::whole(key, v, 0, 999),
            "rowSkew" | "concentricSkew" | "columnSkew" | "radialSkew" => c::number(key, v, -skew, skew),
            _ => c::boolean(key, v),
        }
    }
}

/// An arc's base axis from option value `v`: `"x"` or `"y"` in either case, else `None`.
fn base_axis(v: &Value) -> Option<&'static str> {
    match v.as_str()? {
        s if s.eq_ignore_ascii_case("x") => Some("x"),
        s if s.eq_ignore_ascii_case("y") => Some("y"),
        _ => None,
    }
}

/// Arc segment length from a dialog or preference value, from 1e-9 to 1e6 pt (as the option check
/// takes it).
fn arc_length(v: &Value, current: f64) -> f64 {
    v.as_f64().filter(|n| n.is_finite()).map_or(current, |n| n.abs().clamp(1e-9, 1e6))
}

/// A grid's Default Size side from option value `v`: a finite positive length (at most 1e6 pt),
/// else `current`.
fn grid_length(v: &Value, current: f64) -> f64 {
    v.as_f64().filter(|n| n.is_finite() && *n > 0.0).map_or(current, |n| n.min(1e6))
}

/// A grid divider skew from option value `v`: a finite number within the range, else `current`.
fn grid_skew(v: &Value, current: f64) -> f64 {
    let max = craft_geom::shapes::GRID_SKEW_MAX;
    v.as_f64().filter(|s| s.is_finite()).map_or(current, |s| s.clamp(-max, max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    #[test]
    fn spiral_reports_the_decay_its_command_draws() {
        let mut t = FamilyTool::new("spiral");
        assert_eq!(t.options()["decay"], json!(80.0));
        for (requested, expected) in [(-10.0, 5.0), (5.0, 5.0), (80.0, 80.0), (99.99, 99.99), (100.0, 99.99), (150.0, 99.99), (200.0, 99.99)] {
            t.set_option("decay", &json!(requested));
            assert_eq!(t.options()["decay"], json!(expected));
            let (id, params) = t.command(Point::ZERO, Point::new(100.0, 0.0), Mods::default());
            assert_eq!(id, "shape.spiral");
            assert_eq!(params["decay"], json!(expected));
            // Inspect the actual adjacent radii, not a second copy of the tool's clamp. Decay is per full
            // wind and a segment is a quarter turn, so four segments give the decay.
            let path = craft_geom::shapes::spiral(Point::ZERO, 100.0, params["decay"].as_f64().unwrap(), 2, true);
            let anchors = &path.subpaths[0].anchors;
            let outer = anchors[2].p.distance(Point::ZERO);
            let next = anchors[1].p.distance(Point::ZERO);
            assert!((100.0 * (next / outer).powi(4) - expected).abs() < 1e-9);
        }
        for invalid in [Value::Null, json!("80"), json!(false), json!({})] {
            t.set_option("decay", &invalid);
            assert_eq!(t.options()["decay"], json!(99.99));
        }
    }

    /// A number `tool.setOption` takes is kept as given, and a number the tool would keep as
    /// another value is refused: `decay` past 99.99 is an error.
    #[test]
    fn family_tools_keep_the_numbers_their_option_check_takes() {
        let tries = [-1e9, -150.0, -100.0, -1.0, 0.0, 1e-12, 0.5, 1.0, 2.0, 5.0, 8.0, 99.99, 100.0, 120.0, 150.0, 999.0, 1000.0, 1e6, 1e9];
        for id in ["arc", "spiral", "rectangularGrid", "polarGrid"] {
            let defaults = FamilyTool::new(id).options();
            for (k, _) in defaults.as_object().into_iter().flatten().filter(|(_, v)| v.is_number()) {
                for n in tries {
                    let mut t = FamilyTool::new(id);
                    if t.check_option(k, &json!(n)).is_ok() {
                        t.set_option(k, &json!(n));
                        assert_eq!(t.options()[k].as_f64(), Some(n), "{id} `{k}` = {n}");
                    }
                }
            }
        }
        let t = FamilyTool::new("spiral");
        assert_eq!(t.check_option("decay", &json!(120.0)).err(), Some("`decay` must be a number from 5 to 99.99".into()));
        assert!(t.check_option("decay", &json!(99.99)).is_ok());
    }

    #[test]
    fn normalized_spiral_decay_preserves_existing_capped_paths_within_roundoff() {
        for requested in [100.0, 150.0] {
            let mut t = FamilyTool::new("spiral");
            t.set_option("decay", &json!(requested));
            for clockwise in [false, true] {
                for segments in [2, 10, 1000] {
                    for radius in [1.0, 100.0, 1e6] {
                        let previous = craft_geom::shapes::spiral(Point::ZERO, radius, requested, segments, clockwise);
                        let normalized = craft_geom::shapes::spiral(Point::ZERO, radius, t.decay, segments, clockwise);
                        let old = &previous.subpaths[0].anchors;
                        let new = &normalized.subpaths[0].anchors;
                        assert_eq!(old.len(), new.len());
                        for (a, b) in old.iter().zip(new) {
                            assert_eq!(a.kind, b.kind);
                            for (p, q) in [(a.p, b.p), (a.h_in, b.h_in), (a.h_out, b.h_out)] {
                                assert!(p.distance(q) <= 1e-10 * (1.0 + radius), "{requested}% / {segments} / {radius}: {p:?} != {q:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn grid_drag_and_arrows() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = FamilyTool::new("rectangularGrid");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        assert_eq!(a[0], Action::Begin("Rectangular Grid".into()));
        assert_eq!(
            a[1],
            Action::Preview(
                "shape.rectangularGrid".into(),
                json!({"x": 10.0, "y": 10.0, "width": 50.0, "height": 30.0, "rows": 5, "columns": 5, "rowSkew": 0.0, "columnSkew": 0.0, "frame": true, "fill": false})
            )
        );
        let a = t.key(&cx, ToolKey::Right, Mods::default());
        assert!(matches!(&a[0], Action::Preview(_, v) if v["columns"] == 6));
        // Space held moves the grid at its size; let go, it grows again from there.
        let space = Mods { space: true, ..Mods::default() };
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 50.0).with_mods(space));
        assert!(matches!(&a[..], [Action::Preview(_, v)] if v["x"] == 30.0 && v["y"] == 20.0 && v["width"] == 50.0 && v["height"] == 30.0), "{a:?}");
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 90.0, 60.0));
        assert!(matches!(&a[..], [Action::Preview(_, v)] if v["x"] == 30.0 && v["width"] == 60.0 && v["height"] == 40.0), "{a:?}");
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 90.0, 60.0)), vec![Action::Commit]);
    }

    /// While a grid is dragged out, F/V lower/raise the skew of the horizontal (rectangular) or
    /// radial (polar) dividers by 10 and X/C change that of the vertical or concentric ones, within
    /// ±500; the grid drawn next keeps them.
    #[test]
    fn grid_drag_keys_change_the_divider_skews() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let key = ToolKey::Letter;
        for (id, horizontal_or_radial, vertical_or_concentric) in
            [("rectangularGrid", "rowSkew", "columnSkew"), ("polarGrid", "radialSkew", "concentricSkew")]
        {
            let mut t = FamilyTool::new(id);
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
            assert!(!t.claims_key(&cx, key('f')), "{id}: no drag yet");
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
            // test-lint: allow all-unguarded the 4 letters written here
            assert!("fvxc".chars().all(|c| t.claims_key(&cx, key(c))), "{id}");
            assert!(!t.claims_key(&cx, key('e')), "{id}");
            let skews = |a: Vec<Action>| match &a[..] {
                [Action::Preview(c, v)] if c == &format!("shape.{id}") => (v[horizontal_or_radial].clone(), v[vertical_or_concentric].clone()),
                _ => panic!("{id}: {a:?}"),
            };
            assert_eq!(skews(t.key(&cx, key('v'), Mods::default())), (json!(10.0), json!(0.0)), "{id}: V");
            assert_eq!(skews(t.key(&cx, key('f'), Mods::default())), (json!(0.0), json!(0.0)), "{id}: F");
            assert_eq!(skews(t.key(&cx, key('f'), Mods::default())), (json!(-10.0), json!(0.0)), "{id}: F");
            assert_eq!(skews(t.key(&cx, key('c'), Mods::default())), (json!(-10.0), json!(10.0)), "{id}: C");
            assert_eq!(skews(t.key(&cx, key('x'), Mods::default())), (json!(-10.0), json!(0.0)), "{id}: X");
            for _ in 0..60 {
                t.key(&cx, key('x'), Mods::default());
                t.key(&cx, key('v'), Mods::default());
            }
            assert_eq!(skews(t.key(&cx, key('x'), Mods::default())), (json!(500.0), json!(-500.0)), "{id}: within ±500");
            assert_eq!(skews(t.key(&cx, key('v'), Mods::default())), (json!(500.0), json!(-500.0)), "{id}: within ±500");
            assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 60.0, 40.0)), vec![Action::Commit]);
            assert!(!t.claims_key(&cx, key('v')), "{id}: the drag is over");
            let o = t.options();
            assert_eq!((o[horizontal_or_radial].clone(), o[vertical_or_concentric].clone()), (json!(500.0), json!(-500.0)), "{id}");
        }
    }

    /// #1377: a drag draws with the tool's stored options, which keep to their types and range.
    #[test]
    fn a_grid_drag_uses_the_stored_options() {
        let mut t = FamilyTool::new("polarGrid");
        for (key, value) in [
            ("concentric", json!(2)),
            ("concentricSkew", json!(-40)),
            ("radialSkew", json!(9000)),
            ("compound", json!(true)),
            ("fill", json!(true)),
            // Not this tool's, and not values: ignored.
            ("frame", json!("no")),
            ("concentricSkew", json!("far")),
            ("fill", json!(null)),
        ] {
            t.set_option(key, &value);
        }
        let options = json!({"concentric": 2, "radial": 5, "concentricSkew": -40.0, "radialSkew": 500.0, "compound": true, "fill": true});
        let mut reported = options.clone();
        reported.as_object_mut().unwrap().extend(json!({"width": 100.0, "height": 100.0, "reference": 0}).as_object().unwrap().clone());
        assert_eq!(t.options(), reported);
        let (command, params) = t.command(Point::new(10.0, 20.0), Point::new(40.0, 80.0), Mods::default());
        assert_eq!(command, "shape.polarGrid");
        let mut want = options;
        want.as_object_mut().unwrap().extend(json!({"x": 10.0, "y": 20.0, "width": 30.0, "height": 60.0}).as_object().unwrap().clone());
        assert_eq!(params, want);
        let mut t = FamilyTool::new("rectangularGrid");
        t.set_option("frame", &json!(false));
        t.set_option("rowSkew", &json!(12.5));
        assert_eq!(
            t.options(),
            json!({"rows": 5, "columns": 5, "rowSkew": 12.5, "columnSkew": 0.0, "frame": false, "fill": false, "width": 100.0, "height": 100.0, "reference": 0})
        );
    }

    #[test]
    fn click_opens_dialog_and_arc_shift() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        assert_eq!(
            t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 10.0, 10.0)),
            vec![Action::Dialog("spiral".into(), json!({"x": 10.0, "y": 10.0}))]
        );
        let t = FamilyTool::new("arc");
        let (c, v) = t.command(Point::new(0.0, 0.0), Point::new(10.0, 4.0), Mods { shift: true, ..Default::default() });
        assert_eq!(c, "shape.arc");
        assert_eq!(
            v,
            json!({
                "x1": 0.0,
                "y1": 0.0,
                "x2": 10.0,
                "y2": 10.0,
                "baseAlong": "x",
                "slope": 50.0,
                "closed": false,
                "fillArc": false,
            })
        );
    }

    /// An arc drag sends its ends in the drag's direction, the press first and the pointer second,
    /// whichever way it goes; the size label shows the arc's width and height, the drag's run along
    /// each axis.
    #[test]
    fn arc_drag_runs_from_the_press_to_the_pointer_in_every_direction() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        cx.measurement_labels = true;
        for (x, y) in [(160.0, 140.0), (40.0, 140.0), (40.0, 60.0), (160.0, 60.0)] {
            let mut t = FamilyTool::new("arc");
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y));
            let Some(Action::Preview(c, v)) = a.last() else { panic!("{a:?}") };
            assert_eq!(c, "shape.arc");
            assert_eq!((v["x1"].clone(), v["y1"].clone(), v["x2"].clone(), v["y2"].clone()), (json!(100.0), json!(100.0), json!(x), json!(y)), "{v}");
            let label = cx.size_label(60.0, 40.0);
            assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if *text == label)), "to ({x}, {y})");
        }
    }

    /// The label of a drag is as far right of and below the pointer on screen in a turned view as in a straight one, so
    /// it stays clear of the mark beside the crosshair: the arc, spiral and grid tools and the Line Segment tool.
    #[test]
    fn a_drags_label_stays_right_of_and_below_the_pointer_in_a_turned_view() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        for id in ["arc", "spiral", "rectangularGrid", "polarGrid", "lineSegment"] {
            let offset = |deg: f64| {
                let c = ToolContext { smart_guides: false, measurement_labels: true, screen: turned_view(deg), ..cx(&d, &s, &p) };
                let to = Point::new(160.0, 140.0);
                let mut t = crate::create(id);
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
                t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
                let at = t.overlays(&c).iter().find_map(|o| if let Overlay::Measure { p, .. } = o { Some(*p) } else { None });
                crate::select::screen_offset(&c, at.expect("a label") - to)
            };
            let straight = offset(0.0);
            assert!(straight.0 > 0.0 && straight.1 > 0.0, "{id}: {straight:?}");
            for deg in [90.0, 180.0] {
                let turned = offset(deg);
                assert!((turned.0 - straight.0).abs() < 1e-6 && (turned.1 - straight.1).abs() < 1e-6, "{id} at {deg}: {turned:?}, not {straight:?}");
            }
        }
    }

    /// A drag whose corner snaps away from the pointer keeps its label right of and below the pointer, where the
    /// crosshair is, and still measures to the snapped corner: here a gridline up and left of the pointer.
    #[test]
    fn a_drags_label_stays_by_the_pointer_when_the_corner_snaps_away() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 1 };
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: false, measurement_labels: true, snap_to_grid: true, force_snap_to_grid: true, ..cx(&d, &s, &p) };
        let (from, to, snapped) = (Point::new(100.0, 100.0), Point::new(226.0, 226.0), Point::new(200.0, 200.0));
        for id in ["arc", "spiral", "rectangularGrid", "polarGrid", "lineSegment", "rectangle", "ellipse"] {
            let mut t = crate::create(id);
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
            let o = t.overlays(&c);
            let label = o.iter().find_map(|o| if let Overlay::Measure { p, text } = o { Some((*p, text.clone())) } else { None });
            let (at, text) = label.expect("a label");
            assert_eq!(at, past_mark(&c, to), "{id}");
            let want = if id == "lineSegment" { c.segment_measure_label(from, snapped) } else { c.size_label(100.0, 100.0) };
            assert_eq!(text, want, "{id}");
        }
    }

    /// Space held during an arc drag moves the drag's origin with the pointer, so the arc's first
    /// end leaves the press and the arc keeps its size; let go, the second end follows the pointer
    /// again from the moved origin.
    #[test]
    fn arc_drag_with_space_moves_its_first_end_with_the_pointer() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let ends = |a: &[Action]| match a.last() {
            Some(Action::Preview(c, v)) if c == "shape.arc" => (v["x1"].clone(), v["y1"].clone(), v["x2"].clone(), v["y2"].clone()),
            _ => panic!("{a:?}"),
        };
        let mut t = FamilyTool::new("arc");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 140.0));
        assert_eq!(ends(&a), (json!(100.0), json!(100.0), json!(160.0), json!(140.0)));
        let space = Mods { space: true, ..Mods::default() };
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 170.0, 150.0).with_mods(space));
        assert_eq!(ends(&a), (json!(110.0), json!(110.0), json!(170.0), json!(150.0)), "Space moves the arc at its size");
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 190.0, 120.0));
        assert_eq!(ends(&a), (json!(110.0), json!(110.0), json!(190.0), json!(120.0)), "the origin stays where Space left it");
    }

    /// While a spiral is dragged out, Alt and Ctrl/Cmd keep its inner end at the distance from the
    /// center it had when the key went down as the outer end follows the pointer: Alt adds or
    /// removes whole winds of four segments and Ctrl/Cmd changes the decay. The new values stay
    /// once the key is let go, and for the next spiral. Both keys work with the lowest decay and
    /// many segments.
    #[test]
    fn spiral_drag_alt_changes_its_segments_and_ctrl_its_decay() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let alt = Mods { alt: true, ..Mods::default() };
        let ctrl = Mods { cmd: true, ..Mods::default() };
        let spiral = |a: Vec<Action>| match a.last() {
            Some(Action::Preview(c, v)) if c == "shape.spiral" => {
                (v["radius"].as_f64().unwrap(), v["decay"].as_f64().unwrap(), v["segments"].as_u64().unwrap())
            }
            _ => panic!("{a:?}"),
        };
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0))), (100.0, 80.0, 10));
        // Alt rounds the fitted count to whole winds from the count when Alt goes down.
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(alt))), (100.0, 80.0, 10));
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt))), (200.0, 80.0, 22));
        // ↑ with Alt held adds one, and the held inner end moves with it.
        assert_eq!(spiral(t.key(&cx, ToolKey::Up, alt)).2, 23);
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt))).2, 23);
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0).with_mods(alt))), (50.0, 80.0, 2));
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 101.0, 100.0).with_mods(alt))).2, 2, "at least two");
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0).with_mods(alt))).2, 2);
        // The count stays as the radius follows the pointer again.
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0))), (100.0, 80.0, 2));
        // Ctrl/Cmd fits the decay to the held inner end.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(ctrl));
        let (r, decay, n) = spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0).with_mods(ctrl)));
        assert_eq!((r, decay, n), (50.0, 99.99, 2), "{r} {decay} {n}");
        let (_, decay, _) = spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 400.0, 100.0).with_mods(ctrl)));
        assert!((decay - 80.0 / 9.0).abs() < 1e-9, "{decay}");
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.5, 100.0).with_mods(ctrl))).1, 99.99, "at most 99.99 %");
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 1e20, 100.0).with_mods(ctrl))).1, 5.0, "at least 5 %");
        let (_, decay, _) = spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(ctrl)));
        assert!((decay - 20.0).abs() < 1e-9, "{decay}");
        // Let go: the decay stays, and the spiral drawn next keeps both.
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 100.0))), (150.0, decay, 2));
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 100.0)), vec![Action::Commit]);
        assert_eq!((t.options()["decay"].as_f64(), t.options()["segments"].clone()), (Some(decay), json!(2)));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        let (_, d2, n2) = spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 140.0).with_mods(alt)));
        assert_eq!((d2, n2), (decay, 2), "a new drag holds the end anew");
        // Low decay over many winds still fits using logarithms.
        let mut t = FamilyTool::new("spiral");
        t.set_option("decay", &json!(5.0));
        t.set_option("segments", &json!(300));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(ctrl));
        let (_, decay, _) = spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0).with_mods(ctrl)));
        assert!((decay - 5.0 * 2f64.powf(4.0 / 300.0)).abs() < 1e-9, "{decay}");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0));
        // Alt: a large radius increase adds a whole wind.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 100.0).with_mods(alt));
        assert_eq!(spiral(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200100.0, 100.0).with_mods(alt))).2, 312);
    }

    /// Switching between Alt and Ctrl/Cmd keeps the held inner end and uses the current segment
    /// count when Alt resumes. Escape clears the held end and puts back the segments and decay
    /// from before the drag.
    #[test]
    fn spiral_drag_switches_between_alt_and_ctrl_and_escape_lets_go_of_the_inner_end() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let alt = Mods { alt: true, ..Mods::default() };
        let ctrl = Mods { cmd: true, ..Mods::default() };
        let both = Mods { alt: true, cmd: true, ..Mods::default() };
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt));
        assert_eq!(t.segments, 22);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(both));
        assert_eq!(t.segments, 22, "Ctrl/Cmd takes precedence");
        let decay = t.decay;
        assert!(decay > 80.0);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(ctrl));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt));
        assert_eq!(t.segments, 50, "Alt resumes from the current count with the held end");
        assert_eq!(t.decay, decay);
        t.key(&cx, ToolKey::Escape, alt);
        assert_eq!(t.spiral_end, None);
        assert_eq!(t.spiral_alt_base, None);
        assert_eq!((t.segments, t.decay), (10, 80.0), "the options from before the drag");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt));
        assert_eq!(t.segments, 22, "a new drag holds a new inner end");
    }

    /// Escape during a drag puts back every option the drag's keys changed, for the next drag and
    /// the tool's options; a drag that is let go keeps them.
    #[test]
    fn escape_puts_back_the_options_a_drag_changed() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let keys = |id: &str| -> Vec<ToolKey> {
            match id {
                "arc" => vec![ToolKey::Up, ToolKey::Letter('c'), ToolKey::Letter('f')],
                "spiral" => vec![ToolKey::Up],
                _ => vec![ToolKey::Up, ToolKey::Right, ToolKey::Letter('v'), ToolKey::Letter('c')],
            }
        };
        let arc_and_spiral = ["slope", "closed", "baseAlong", "segments", "decay"];
        let grids = ["rows", "columns", "concentric", "radial", "rowSkew", "columnSkew", "concentricSkew", "radialSkew"];
        let pick = |v: &Value| arc_and_spiral.iter().chain(&grids).filter_map(|f| v.get(*f).map(|x| (*f, x.clone()))).collect::<Vec<_>>();
        for id in ["arc", "spiral", "rectangularGrid", "polarGrid"] {
            let mut t = FamilyTool::new(id);
            let preview = |a: Vec<Action>| match a.last() {
                Some(Action::Preview(_, v)) => v.clone(),
                _ => panic!("{id}: {a:?}"),
            };
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
            let before = pick(&preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0))));
            let options = t.options();
            let mut changed = before.clone();
            for k in keys(id) {
                changed = pick(&preview(t.key(&cx, k, Mods::default())));
            }
            assert_ne!(changed, before, "{id}: the keys change the options");
            assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{id}");
            assert_eq!(t.options(), options, "{id}: the tool's options");
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
            let next = pick(&preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0))));
            assert_eq!(next, before, "{id}: the next drag");
            // A drag that is let go keeps what its keys changed.
            for k in keys(id) {
                t.key(&cx, k, Mods::default());
            }
            assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 60.0, 40.0)), vec![Action::Commit]);
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
            let kept = pick(&preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0))));
            assert_eq!(kept, changed, "{id}: a finished drag keeps them");
            t.key(&cx, ToolKey::Escape, Mods::default());
            assert_eq!(pick(&t.options()), changed, "{id}: Escape puts back only what this drag changed");
        }
    }

    /// Alt and Ctrl/Cmd change a spiral's segments and decay as it is dragged out; Escape puts
    /// both back.
    #[test]
    fn escape_puts_back_the_spiral_decay_and_segments_alt_and_ctrl_changed() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let alt = Mods { alt: true, ..Mods::default() };
        let ctrl = Mods { cmd: true, ..Mods::default() };
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(alt));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 300.0, 100.0).with_mods(ctrl));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(ctrl));
        assert!(t.segments != 10 && t.decay != 80.0, "{} {}", t.segments, t.decay);
        t.key(&cx, ToolKey::Escape, ctrl);
        assert_eq!((t.segments, t.decay), (10, 80.0));
    }

    /// An option set while a shape is dragged out (`tool.setOption`) stays when Escape cancels
    /// the drag; the options only the drag's keys changed go back.
    #[test]
    fn escape_keeps_an_option_set_during_the_drag() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = FamilyTool::new("rectangularGrid");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        t.key(&cx, ToolKey::Up, Mods::default());
        t.key(&cx, ToolKey::Right, Mods::default());
        t.set_option("columns", &json!(9));
        t.set_option("rowSkew", &json!(30.0));
        t.key(&cx, ToolKey::Escape, Mods::default());
        let o = t.options();
        assert_eq!((o["rows"].clone(), o["columns"].clone(), o["rowSkew"].clone()), (json!(5), json!(9), json!(30.0)));
        let mut t = FamilyTool::new("arc");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        t.key(&cx, ToolKey::Letter('c'), Mods::default());
        t.set_option("slope", &json!(-20.0));
        t.key(&cx, ToolKey::Escape, Mods::default());
        let o = t.options();
        assert_eq!((o["closed"].clone(), o["slope"].clone()), (json!(false), json!(-20.0)));
        // A value the option ignores leaves the starting value for Escape.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        t.key(&cx, ToolKey::Up, Mods::default());
        t.key(&cx, ToolKey::Letter('c'), Mods::default());
        t.key(&cx, ToolKey::Letter('f'), Mods::default());
        for (k, v) in [("slope", json!("steep")), ("closed", json!(1)), ("baseAlong", json!(null))] {
            t.set_option(k, &v);
        }
        t.key(&cx, ToolKey::Escape, Mods::default());
        let o = t.options();
        assert_eq!((o["slope"].clone(), o["closed"].clone(), o["baseAlong"].clone()), (json!(-20.0), json!(false), json!("x")));
    }

    /// Values that are not whole numbers, as a damaged preferences file can hold them.
    fn not_whole_numbers() -> [Value; 9] {
        [json!("12"), json!("NaN"), json!(null), json!(true), json!(-3), json!(2.5), json!(1e300), json!({}), json!([7])]
    }

    /// A spiral's segments and a grid's dividers keep their current count for a value that is not a
    /// whole number; a whole number still sets the count within its range.
    #[test]
    fn family_tools_keep_their_counts_for_a_value_that_is_not_a_whole_number() {
        for (id, key, set, high) in [
            ("spiral", "segments", 23, 1000),
            ("rectangularGrid", "rows", 7, 999),
            ("rectangularGrid", "columns", 8, 999),
            ("polarGrid", "concentric", 7, 999),
            ("polarGrid", "radial", 8, 999),
        ] {
            let mut t = FamilyTool::new(id);
            t.set_option(key, &json!(set));
            let before = t.options();
            for v in not_whole_numbers() {
                t.set_option(key, &v);
                assert_eq!(t.options(), before, "{id} {key} {v}");
            }
            t.set_option(key, &json!(u64::MAX));
            assert_eq!(t.options()[key], json!(high), "{id} {key}");
        }
        let mut t = FamilyTool::new("spiral");
        t.set_option("segments", &json!(1));
        assert_eq!(t.options()["segments"], json!(2));
    }

    /// The Arc tool keeps its base axis for a value other than x or y.
    #[test]
    fn arc_keeps_its_base_axis_for_a_value_other_than_x_or_y() {
        let mut t = FamilyTool::new("arc");
        t.set_option("baseAlong", &json!("Y"));
        for v in [json!("z"), json!(""), json!("xy"), json!(null), json!(1)] {
            t.set_option("baseAlong", &v);
            assert_eq!(t.options()["baseAlong"], json!("y"), "{v}");
        }
        t.set_option("baseAlong", &json!("X"));
        assert_eq!(t.options()["baseAlong"], json!("x"));
    }

    /// A count or base axis the option ignores while a shape is dragged out leaves the drag's
    /// starting value for Escape.
    #[test]
    fn escape_puts_back_the_drag_start_counts_after_an_ignored_value() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        for (id, keys) in [
            ("spiral", vec!["segments"]),
            ("rectangularGrid", vec!["rows", "columns"]),
            ("polarGrid", vec!["concentric", "radial"]),
            ("arc", vec!["baseAlong"]),
        ] {
            let mut t = FamilyTool::new(id);
            let start = t.options();
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
            t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
            for k in [ToolKey::Up, ToolKey::Right, ToolKey::Letter('f')] {
                t.key(&cx, k, Mods::default());
            }
            assert_ne!(t.options(), start, "{id}");
            for k in &keys {
                for v in not_whole_numbers().into_iter().chain([json!("z")]) {
                    t.set_option(k, &v);
                }
            }
            t.key(&cx, ToolKey::Escape, Mods::default());
            assert_eq!(t.options(), start, "{id}");
        }
    }

    /// Alt adjusts the segment count in whole winds while keeping it within 2 to 1000.
    #[test]
    fn spiral_drag_alt_keeps_the_segments_within_2_to_1000() {
        let mut t = FamilyTool::new("spiral");
        let alt = Mods { alt: true, ..Mods::default() };
        let start = Point::new(0.0, 0.0);
        t.hold_spiral_end(start, Point::new(100.0, 0.0), alt);
        t.hold_spiral_end(start, Point::new(200.0, 0.0), alt);
        assert_eq!(t.segments, 22);
        t.hold_spiral_end(start, Point::new(0.01, 0.0), alt);
        assert_eq!(t.segments, 2);
        t.hold_spiral_end(start, Point::new(1e150, 0.0), alt);
        assert_eq!(t.segments, 1000);
    }

    #[test]
    fn spiral_drag_arrows_and_release_clear_the_right_held_state() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let alt = Mods { alt: true, ..Mods::default() };
        let both = Mods { alt: true, cmd: true, ..Mods::default() };
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(both));
        t.key(&cx, ToolKey::Up, both);
        assert_eq!(t.segments, 11);
        assert_eq!(t.spiral_alt_base, None, "Ctrl/Cmd still takes precedence after Up");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(alt));
        assert_eq!(t.spiral_alt_base, Some(11), "Alt starts from the current count");
        t.key(&cx, ToolKey::Down, alt);
        assert_eq!(t.segments, 10);
        assert_eq!(t.spiral_alt_base, Some(10));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 100.0).with_mods(alt));
        assert_eq!(t.spiral_end, None);
        assert_eq!(t.spiral_alt_base, None);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, 100.0));
        assert_eq!(t.spiral_end, None, "Up after Down clears the held end");
        assert_eq!(t.spiral_alt_base, None, "Up after Down clears the Alt base");
    }

    /// A spiral dragged out turns to the pointer (`rotation` clockwise from the x axis), none to
    /// the right as before; a pointer back on the center keeps the last direction, ↑ keeps it,
    /// Shift and Constrain Angle leave it to the pointer, and the next drag starts from none.
    #[test]
    fn spiral_drag_turns_the_spiral_to_the_pointer() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        cx.constrain_angle = 30.0;
        let preview = |a: Vec<Action>| match &a[..] {
            [.., Action::Preview(c, v)] if c == "shape.spiral" => v.clone(),
            _ => panic!("{a:?}"),
        };
        let shift = Mods { shift: true, ..Mods::default() };
        let mut t = FamilyTool::new("spiral");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        let v = preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 100.0)));
        assert!(v.get("rotation").is_none(), "to the right: {v}");
        assert_eq!(v["radius"], json!(50.0));
        for ((x, y), rotation) in [((100.0, 150.0), 90.0), ((50.0, 100.0), 180.0), ((100.0, 50.0), -90.0), ((130.0, 130.0), 45.0)] {
            let v = preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(shift)));
            assert!((v["rotation"].as_f64().unwrap() - rotation).abs() < 1e-9, "to ({x}, {y}): {v}");
        }
        let v = preview(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 100.0)));
        assert!((v["rotation"].as_f64().unwrap() - 45.0).abs() < 1e-9, "on the center: {v}");
        assert_eq!(v["radius"], json!(0.01));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 140.0));
        let v = preview(t.key(&cx, ToolKey::Up, Mods::default()));
        assert!((v["rotation"].as_f64().unwrap() - 90.0).abs() < 1e-9, "after ↑: {v}");
        assert_eq!(v["segments"], json!(11));
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, 140.0)), vec![Action::Commit]);
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        assert_eq!(t.spiral_bearing, 0.0, "a new drag starts from none");
    }

    #[test]
    fn arc_drag_uses_stored_segment_options() {
        let mut t = FamilyTool::new("arc");
        for (key, value) in [
            ("lengthX", json!(80.0)),
            ("lengthY", json!(40.0)),
            ("reference", json!(4)),
            ("baseAlong", json!("y")),
            ("slope", json!(-25.0)),
            ("closed", json!(true)),
            ("fillArc", json!(true)),
        ] {
            t.set_option(key, &value);
        }
        let (command, params) = t.command(Point::new(10.0, 20.0), Point::new(50.0, 70.0), Mods::default());
        assert_eq!(command, "shape.arc");
        // The dialog's lengths and reference point are for a click; a drag runs from the press to
        // the pointer.
        assert_eq!(
            params,
            json!({
                "x1": 10.0,
                "y1": 20.0,
                "x2": 50.0,
                "y2": 70.0,
                "baseAlong": "y",
                "slope": -25.0,
                "closed": true,
                "fillArc": true,
            })
        );
        // A length past 1e6 pt is kept at 1e6, which `tool.setOption` takes back.
        t.set_option("lengthX", &json!(-1e9));
        assert_eq!(t.options()["lengthX"], json!(1e6));
        assert_eq!(t.check_option("lengthX", &t.options()["lengthX"]), Ok(()));
    }

    /// While an arc is dragged out, C switches it between open and closed, F switches its base
    /// between the X and Y axes and ↑/↓ change its slope by 10 within −100…100; the arc drawn
    /// next keeps them.
    #[test]
    fn arc_drag_keys_change_its_type_base_and_slope() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        let mut t = FamilyTool::new("arc");
        let (c, f) = (ToolKey::Letter('c'), ToolKey::Letter('f'));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        assert!(!t.claims_key(&cx, c), "no drag yet");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        assert!(t.claims_key(&cx, c) && t.claims_key(&cx, f) && !t.claims_key(&cx, ToolKey::Letter('e')));
        let preview = |a: Vec<Action>| match &a[..] {
            [Action::Preview(c, v)] if c == "shape.arc" => v.clone(),
            _ => panic!("{a:?}"),
        };
        let v = preview(t.key(&cx, c, Mods::default()));
        assert_eq!((v["closed"].clone(), v["baseAlong"].clone(), v["slope"].clone()), (json!(true), json!("x"), json!(50.0)));
        let v = preview(t.key(&cx, f, Mods::default()));
        assert_eq!((v["closed"].clone(), v["baseAlong"].clone()), (json!(true), json!("y")));
        assert_eq!(
            (v["x1"].clone(), v["y1"].clone(), v["x2"].clone(), v["y2"].clone()),
            (json!(10.0), json!(10.0), json!(60.0), json!(40.0)),
            "the ends stay at the press and the pointer"
        );
        assert_eq!(preview(t.key(&cx, ToolKey::Up, Mods::default()))["slope"], json!(60.0));
        for _ in 0..30 {
            t.key(&cx, ToolKey::Down, Mods::default());
        }
        assert_eq!(preview(t.key(&cx, ToolKey::Down, Mods::default()))["slope"], json!(-100.0));
        for _ in 0..30 {
            t.key(&cx, ToolKey::Up, Mods::default());
        }
        assert_eq!(preview(t.key(&cx, ToolKey::Up, Mods::default()))["slope"], json!(100.0));
        let v = preview(t.key(&cx, c, Mods::default()));
        assert_eq!(v["closed"], json!(false), "C again opens it");
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 60.0, 40.0)), vec![Action::Commit]);
        assert!(!t.claims_key(&cx, c), "the drag is over");
        let o = t.options();
        assert_eq!((o["closed"].clone(), o["baseAlong"].clone(), o["slope"].clone()), (json!(false), json!("y"), json!(100.0)));
        // The Spiral tool leaves C and F to their shortcuts.
        let mut g = FamilyTool::new("spiral");
        g.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        g.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 60.0, 40.0));
        assert!(!g.claims_key(&cx, c) && !g.claims_key(&cx, f));
    }

    /// General › Constrain Angle: grids are drawn along the turned axes, Shift's square too; at 0°
    /// and whole turns as before.
    #[test]
    fn grids_follow_the_constrain_angle() {
        let t = FamilyTool::new("polarGrid");
        let (a, b) = (Point::new(100.0, 100.0), Point::new(160.0, 120.0));
        let flat = t.command(a, b, Mods::default());
        assert_eq!(t.command_at(a, b, Mods::default(), 360.0), flat);
        assert_eq!(t.command_at(a, b, Mods::default(), -720.0), flat);
        let (_, v) = t.command_at(a, b, Mods::default(), 90.0);
        assert_eq!(
            v,
            json!({"x": 120.0, "y": 80.0, "width": 20.0, "height": 60.0, "rotation": -90.0, "concentric": 5, "radial": 5, "concentricSkew": 0.0, "radialSkew": 0.0, "compound": false, "fill": false})
        );
        let shift = Mods { shift: true, ..Mods::default() };
        let (_, v) = FamilyTool::new("rectangularGrid").command_at(a, b, shift, 30.0);
        assert!((v["width"].as_f64().unwrap() - v["height"].as_f64().unwrap()).abs() < 1e-9, "a square along the turned axes: {v}");
        assert_eq!(v["rotation"], json!(-30.0));
    }

    /// General › Constrain Angle: an arc is drawn along the turned axes, turned about its first
    /// end so that its second end is on the pointer; Shift's equal lengths are taken along the
    /// turned axes, and F, C and ↑ keep the turn and the ends; at whole turns the arc is the one
    /// drawn at 0°.
    #[test]
    fn arcs_follow_the_constrain_angle() {
        let t = FamilyTool::new("arc");
        let (a, b) = (Point::new(100.0, 100.0), Point::new(160.0, 120.0));
        let flat = t.command(a, b, Mods::default());
        assert!(flat.1.get("rotation").is_none(), "{flat:?}");
        let ends = |v: &Value| [&v["x1"], &v["y1"], &v["x2"], &v["y2"]].map(|n| n.as_f64().unwrap());
        assert_eq!(ends(&flat.1), [100.0, 100.0, 160.0, 120.0], "{flat:?}");
        assert_eq!(t.command_at(a, b, Mods::default(), 360.0), flat);
        // At 90° the drag runs 20 along the turned x axis and 60 along the turned y axis; the arc
        // starts at the press and turns about it.
        let (c, v) = t.command_at(a, b, Mods::default(), 90.0);
        assert_eq!(c, "shape.arc");
        let run = |v: &Value| ((v["x2"].as_f64().unwrap() - v["x1"].as_f64().unwrap()), (v["y2"].as_f64().unwrap() - v["y1"].as_f64().unwrap()));
        assert_eq!((v["x1"].clone(), v["y1"].clone(), v["rotation"].clone()), (json!(100.0), json!(100.0), json!(-90.0)), "{v}");
        // Turning the run by `rotation` degrees clockwise on the y-down page lands it on the pointer.
        let turned = |v: &Value| {
            let (dx, dy) = run(v);
            let r = v["rotation"].as_f64().unwrap().to_radians();
            (dx * r.cos() - dy * r.sin(), dx * r.sin() + dy * r.cos())
        };
        let (dx, dy) = run(&v);
        assert!((dx.abs() - 20.0).abs() < 1e-9 && (dy.abs() - 60.0).abs() < 1e-9, "{v}");
        let (px, py) = turned(&v);
        assert!((px - 60.0).abs() < 1e-9 && (py - 20.0).abs() < 1e-9, "the end on the pointer: {v}");
        let shift = Mods { shift: true, ..Mods::default() };
        let (_, v) = t.command_at(a, b, shift, 30.0);
        let (dx, dy) = run(&v);
        assert!(dx.abs() > 1.0 && (dx.abs() - dy.abs()).abs() < 1e-9, "equal along the turned axes: {v}");
        assert_eq!(v["rotation"], json!(-30.0));
        // The square's corner is on the pointer's side of the press along both turned axes: the
        // pointer's run (60, 20) taken back through a turn of 30° clockwise on the y-down page.
        let r = 30f64.to_radians();
        let (ux, uy) = (60.0 * r.cos() - 20.0 * r.sin(), 60.0 * r.sin() + 20.0 * r.cos());
        assert!(dx * ux > 0.0 && dy * uy > 0.0, "toward the pointer: {v}");

        // A Shift drag at 30°: the pointer is not held to the page's diagonal.
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.smart_guides = false;
        cx.constrain_angle = 30.0;
        let mut t = FamilyTool::new("arc");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
        let out = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 70.0, 30.0).with_mods(shift));
        let expected = t.command_at(Point::new(10.0, 10.0), Point::new(70.0, 30.0), shift, 30.0);
        assert_eq!(out, vec![Action::Begin("Arc".into()), Action::Preview(expected.0, expected.1.clone())]);
        let preview = |a: Vec<Action>| match &a[..] {
            [Action::Preview(c, v)] if c == "shape.arc" => v.clone(),
            _ => panic!("{a:?}"),
        };
        let v = preview(t.key(&cx, ToolKey::Letter('f'), Mods::default()));
        assert_eq!(v["baseAlong"], json!("y"));
        let v = preview(t.key(&cx, ToolKey::Letter('c'), Mods::default()));
        assert_eq!(v["closed"], json!(true));
        let v = preview(t.key(&cx, ToolKey::Up, Mods::default()));
        assert_eq!(v["slope"], json!(60.0));
        for k in ["x1", "y1", "x2", "y2", "rotation"] {
            assert_eq!(v[k], expected.1[k], "{k} stays");
        }
    }

    /// The start and the dragged corner snap to Smart Guides (#506), Shift sliding the corner of
    /// a square grid along its diagonal into line.
    #[test]
    fn corners_snap_to_smart_guides() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = FamilyTool::new("rectangularGrid");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 202.0, 99.0));
        let shift = Mods { shift: true, ..Mods::default() };
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 255.0, 147.0).with_mods(shift));
        assert!(
            matches!(&a[..], [Action::Begin(_), Action::Preview(_, v)] if v["x"] == 200.0 && v["y"] == 100.0 && v["width"] == 50.0 && v["height"] == 50.0),
            "{a:?}"
        );
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align")));
    }

    /// The "anchor" label a hover shows goes when the pointer leaves the canvas.
    #[test]
    fn leaving_the_canvas_drops_the_hover_label() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let label = |o: &[Overlay]| o.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "anchor"));
        for id in ["arc", "spiral", "rectangularGrid", "polarGrid"] {
            let mut t = FamilyTool::new(id);
            t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 98.0, 102.0));
            assert!(label(&t.overlays(&cx)), "{id}");
            t.hover_ended(&cx);
            assert!(!label(&t.overlays(&cx)), "{id}: {:?}", t.overlays(&cx));
        }
    }

    /// A grid's Default Size and Reference Point are options for a click's dialog; the drag
    /// draws the box it is dragged to and leaves them out of its command.
    #[test]
    fn grid_default_size_is_an_option_the_drag_leaves_out() {
        for id in ["rectangularGrid", "polarGrid"] {
            let mut t = FamilyTool::new(id);
            for (k, v) in [("width", json!(150.0)), ("height", json!(-3.0)), ("reference", json!(4))] {
                t.set_option(k, &v);
            }
            let o = t.options();
            assert_eq!((o["width"].clone(), o["height"].clone(), o["reference"].clone()), (json!(150.0), json!(100.0), json!(4)), "{id}");
            let (_, p) = t.command(Point::new(0.0, 0.0), Point::new(40.0, 30.0), Mods::default());
            assert!(p.get("reference").is_none(), "{id}: {p}");
            assert_eq!((p["width"].clone(), p["height"].clone()), (json!(40.0), json!(30.0)), "{id}");
        }
    }
}
