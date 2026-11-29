use super::targets::{Targets, span};
use super::{
    Affine, ContactDomain, GlyphSnap, GuideStyle, Handle, HitOptions, Line, NodeId, OrientedBox, Overlay, ParamCurve, ParamCurveDeriv,
    ParamCurveNearest, PathSeg, Point, Rect, ScreenFrame, ToolContext, Vec2, constrain_angle_from, hit_test,
};
use crate::PixelOp;

/// Where curves `a` and `b` cross near `p`: a point projected from one onto the other and back
/// settles where they meet (none when they don't nearby).
pub(super) fn meeting(a: &PathSeg, b: &PathSeg, p: Point) -> Option<Point> {
    let mut q = p;
    for _ in 0..32 {
        let on_a = a.eval(a.nearest(q, 1e-9).t);
        q = b.eval(b.nearest(on_a, 1e-9).t);
        if on_a.distance(q) <= 1e-6 {
            return Some(q);
        }
    }
    None
}

/// The direction of `seg` at `t` (not normalised; zero in a cusp).
pub(super) fn seg_direction(seg: &PathSeg, t: f64) -> Vec2 {
    match seg {
        PathSeg::Line(l) => l.p1 - l.p0,
        PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
    }
}

/// The parameters in (0, 1) where the line from `at` to `seg` is square to it (`perpendicular`)
/// or grazes it, found by sampling the curve for a change of sign and bisecting. A sample where
/// the line is exactly square or grazing, and its neighbors are not, is one of them too: no sign
/// changes on either side of it.
pub(super) fn touch_params(seg: &PathSeg, at: Point, perpendicular: bool) -> Vec<f64> {
    const STEPS: usize = 24;
    let f = |t: f64| {
        let (v, d) = (seg.eval(t) - at, seg_direction(seg, t));
        if perpendicular { v.dot(d) } else { v.cross(d) }
    };
    let mut out = vec![];
    let mut prev = (0.0, f(0.0));
    for i in 1..=STEPS {
        let t = i as f64 / STEPS as f64;
        let cur = (t, f(t));
        if cur.1 == 0.0 {
            // Not at the end (t = 1), not where `at` lies on the curve or the direction is zero
            // (a cusp), and not along a stretch that is zero throughout, such as a straight
            // curve seen from its own line. The sign need not change: the tangent at an
            // inflection touches zero without crossing it.
            let isolated = |n: f64| n.is_finite() && n != 0.0;
            let (v, d) = (seg.eval(t) - at, seg_direction(seg, t));
            if i < STEPS && isolated(prev.1) && isolated(f((i + 1) as f64 / STEPS as f64)) && v.hypot() * d.hypot() > 1e-12 {
                out.push(t);
            }
        } else if prev.1.is_finite() && cur.1.is_finite() && prev.1 * cur.1 < 0.0 {
            let (mut lo, mut hi) = (prev, cur);
            for _ in 0..40 {
                let mid = 0.5 * (lo.0 + hi.0);
                let m = (mid, f(mid));
                if lo.1 * m.1 <= 0.0 {
                    hi = m;
                } else {
                    lo = m;
                }
            }
            let t = 0.5 * (lo.0 + hi.0);
            // A jump through a cusp changes sign without crossing zero: the line must really
            // run along (or square to) the curve there.
            let (v, d) = (seg.eval(t) - at, seg_direction(seg, t));
            let scale = v.hypot() * d.hypot();
            if scale > 1e-12 && f(t).abs() <= 1e-3 * scale {
                out.push(t);
            }
        }
        prev = cur;
    }
    out
}

/// Where a press at `p` takes hold of `path` by its outline: the point of the path nearest `p`,
/// when it is within `reach`, and on a straight segment exactly on its line. A path dragged by a
/// press on its stroke or beside its edge snaps by that point of the path, so it is the path that
/// lands on a ruler guide or lines up, not the pressed spot a few pixels beside it (#3701).
pub(crate) fn hold_on_path(path: &vectorcraft_geom::PathData, p: Point, reach: f64) -> Option<Point> {
    let (si, seg, _, q, d) = path.nearest(p)?;
    if d > reach {
        return None;
    }
    let sp = path.subpaths.get(si)?;
    if !sp.segment_is_line(seg) {
        return Some(q);
    }
    let c = sp.segment(seg);
    let line = Line::new(c.p0, c.p3);
    Some(line.eval(line.nearest(p, 0.0).t))
}

/// Snap `p` for a drawing tool when smart guides (or grid snapping) are on.
pub fn snap_draw(cx: &ToolContext, p: Point, exclude: &[NodeId]) -> (Point, Vec<Overlay>) {
    snap_with(cx, p, || Targets::collect(cx.doc, exclude, None).with_stroke_edges(cx, exclude, None))
}

/// Snap `p` to pixels or the grid when they are on, else to the smart guide `targets`, else (Snap
/// to Point) to their anchors and the ruler guides within the Snap to Point distance.
fn snap_with(cx: &ToolContext, p: Point, targets: impl FnOnce() -> Targets) -> (Point, Vec<Overlay>) {
    PointSnap::new(cx, targets).snap(cx, p)
}

/// Snapping for a dragged point, its targets gathered once (when the drag begins): what
/// [`snap_draw`] does for a point at a time.
pub struct PointSnap {
    /// The smart guide targets, or with Smart Guides off those of Snap to Point, and how near (in
    /// screen pixels) they pull; none with pixels or the grid snapping instead, or nothing on.
    targets: Option<(Targets, f64)>,
    /// The kind of edit the point serves: whether Snap to Pixel rounds it
    /// ([`ToolContext::snaps_to_pixel`]).
    op: PixelOp,
    /// For a scale with Smart Guides and Use Preview Bounds on: the selection's geometric bounds,
    /// whose edges line up with the other art's geometric bounds while the handle drags the visual
    /// box ([`Self::snap_scale`]).
    edges: Option<OrientedBox>,
}

impl PointSnap {
    /// Snapping for a drawn point.
    pub fn new(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Drawing, targets)
    }

    /// Snapping for a moved point (an anchor, or the selection held by one).
    pub fn moving(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Moving, targets)
    }

    /// Snapping for a dragged handle that scales ([`Self::snap_scale`]).
    pub fn scaling(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Scaling, targets)
    }

    /// [`Self::scaling`] for the selection's bounding box: with Smart Guides and Use Preview
    /// Bounds on, the selection's geometric bounds are the edges that line up.
    pub fn scaling_selection(cx: &ToolContext) -> Self {
        let mut snap = Self::scaling(cx, || Targets::for_scale(cx));
        if snap.targets.is_some() && cx.smart_guides && cx.preview_bounds {
            let geometric = vectorcraft_effects::preview::Measure { preview: false, ..cx.bounds_measure() };
            snap.edges = vectorcraft_effects::preview::oriented_bounds_with(cx.doc, &cx.selection.objects, geometric);
        }
        snap
    }

    fn for_op(cx: &ToolContext, op: PixelOp, targets: impl FnOnce() -> Targets) -> Self {
        let targets = if cx.snaps_to_pixel(op) || cx.snap_to_grid {
            None
        } else if cx.smart_guides {
            // Snap to Point keeps pulling points onto the ruler guides with Smart Guides on (#812).
            let mut t = targets().styled(cx);
            (t.tangent, t.perpendicular) = (cx.snap_tangent, cx.snap_perpendicular);
            Some((if cx.snap_to_point { t.with_rulers(cx) } else { t }, cx.snapping_tolerance))
        } else if cx.snap_to_point {
            Some((targets().for_snap_to_point(cx), cx.snap_tolerance))
        } else {
            None
        };
        Self { targets, op, edges: None }
    }

    /// Snapping for a point placed anywhere, as a drawing tool's ([`DrawSnap`]) is: the art in the
    /// window as targets ([`Targets::for_drawing`]), live text as Snap to Glyph asks.
    pub fn drawn(cx: &ToolContext) -> Self {
        let glyphs = (cx.snap_to_glyph && cx.smart_guides && cx.alignment_guides).then_some(cx.glyph_snap);
        Self::new(cx, || Targets::for_drawing(cx.doc, &[], visible(cx), glyphs).with_stroke_edges(cx, &[], visible(cx)))
    }

    /// Where `p` goes, and the guides showing why.
    pub fn snap(&self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
        self.snap_from(cx, p, None)
    }

    /// Where a drawn point `p` leaving `from` goes ([`Targets::snap_from`]), and the guides
    /// showing why. Pixels and the grid round it before Shift turns it onto its angle.
    pub fn snap_from(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> (Point, Vec<Overlay>) {
        self.snap_from_with_stroke_minimum(cx, p, from, None)
    }

    fn snap_from_with_stroke_minimum(&self, cx: &ToolContext, p: Point, from: Option<&Leave>, minimum: Option<f64>) -> (Point, Vec<Overlay>) {
        let keep = |q: Point| from.and_then(|f| f.constrained(q)).unwrap_or(q);
        if cx.snaps_to_pixel(self.op) {
            return (keep(Point::new(p.x.round(), p.y.round())), vec![]);
        }
        if cx.snap_to_grid {
            return (keep(vectorcraft_geom::snap::snap_point_to_grid(p, cx.grid_step())), vec![]);
        }
        match &self.targets {
            Some((t, tol)) => t.snap_from_with_stroke_minimum(p, from, cx.tol(*tol), minimum),
            None => (keep(p), vec![]),
        }
    }

    /// A Scale-tool pointer: evaluate continuous contacts at the actual solver-placed grab.
    /// Geometry stays lazy so OFF, pixels, grid and absent targets keep their existing route.
    pub(crate) fn snap_scale_pointer(
        &self,
        cx: &ToolContext,
        p: Point,
        along: impl FnOnce() -> Option<Vec2>,
        domain: impl FnOnce() -> Option<ContactDomain>,
        place: impl Fn(Point) -> Point,
    ) -> (Point, Vec<Overlay>) {
        if !cx.snap_to_stroke_edges || !cx.smart_guides || cx.snaps_to_pixel(PixelOp::Scaling) || cx.snap_to_grid {
            return self.snap(cx, p);
        }
        let Some((targets, tol)) = &self.targets else { return self.snap(cx, p) };
        let actual = place(p);
        targets.snap_scaled_point(p, actual, along(), cx.tol(*tol), domain, |contact| {
            let placed = place(contact);
            contact.x.is_finite()
                && contact.y.is_finite()
                && placed.x.is_finite()
                && placed.y.is_finite()
                && placed.distance_squared(contact) <= 1e-14
        })
    }

    /// Snap a bounding-box resize ([`Targets::snap_scale`]) as [`Self::snap`] snaps a point. With
    /// Snap to Pixel on for scaling, the corner or side the handle moves lines up with whole
    /// pixels, and with Snap to Grid on it lines up with the nearest gridline, however far that
    /// is; neither shows guides. Otherwise the handle snaps to the targets [`Self::scaling`]
    /// gathered. With Smart Guides and Use Preview Bounds on, the edges of the selection's
    /// geometric bounds line up with the targets, which are the other art's geometric bounds, while
    /// the handle stays on the visual box (#6436). The margins between the two boxes keep their
    /// size unless Scale Strokes & Effects is on.
    pub fn snap_scale(
        &self,
        cx: &ToolContext,
        bx: &OrientedBox,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
    ) -> (Affine, Vec<Overlay>) {
        let step = if cx.snaps_to_pixel(PixelOp::Scaling) {
            Some(1.0)
        } else if cx.snap_to_grid {
            Some(cx.grid_step()).filter(|s| s.is_finite() && *s > 0.0)
        } else {
            None
        };
        if let Some(step) = step {
            let moved = Handle::ALL.map(|h| bx.to_doc() * (a * h.pos(bx.rect)));
            // Every point the handle moves is within half a step of a gridline, so a tolerance of
            // one step always finds one.
            return (Targets::grid_lines(moved, step).snap_scale(bx, handle, a, proportional, from_center, step).0, vec![]);
        }
        // The geometric box lines up when it turns with the box the handle drags.
        let edges = self.edges.filter(|g| (g.angle - bx.angle).abs() <= 1e-9).map(|g| (g.rect, !cx.scale_strokes));
        match &self.targets {
            Some((t, tol)) => t.snap_scale_edges(bx, edges, handle, a, proportional, from_center, cx.tol(*tol)),
            None => (a, vec![]),
        }
    }
}

/// The Construction Guides angle set new preferences start with.
pub const DEFAULT_CONSTRUCTION_ANGLES: &str = "90° & 45° Angles";

/// The angles (degrees) of the construction guides of a Smart Guides › Angles set: "90°" gives the
/// horizontal and the vertical, "45°" the diagonals, "60°" and "30°" their multiples between those.
pub fn construction_angles(set: &str) -> &'static [f64] {
    match set {
        "30° Angles" => &[30.0, 60.0, 120.0, 150.0],
        "45° Angles" => &[45.0, 135.0],
        "60° Angles" => &[60.0, 120.0],
        "90° Angles" => &[0.0, 90.0],
        "90° & 45° & 30° Angles" => &[0.0, 30.0, 45.0, 60.0, 90.0, 120.0, 135.0, 150.0],
        _ => &[0.0, 45.0, 90.0, 135.0],
    }
}

/// How Shift keeps a drawn point to the point it leaves from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keep {
    /// At steps of `step` degrees counted from `base` (a segment).
    Angle { step: f64, base: f64 },
    /// On a diagonal, as far along as the pointer's farther axis (a square's corner).
    Square,
}

/// The point a drawn point leaves from (the anchor before it, a shape's start) and how it keeps
/// to it: with Shift held at fixed angles round it, and onto the construction guides through it
/// (Smart Guides › Construction Guides).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leave {
    pub at: Point,
    /// Shift held: how the point keeps to `at`.
    shift: Option<Keep>,
    /// The angles of the construction guides through `at` (none with them off).
    angles: &'static [f64],
    /// A drawn segment: it may land square to a segment or grazing a curve (a box does not).
    pub(super) contact: bool,
}

impl Leave {
    /// A segment from `at` (Pen, Curvature, Line Segment): Shift keeps it at 45° steps from
    /// General › Constrain Angle; with Smart Guides on it lands on the construction guides.
    pub fn segment(cx: &ToolContext, at: Point, shift: bool) -> Self {
        Self {
            at,
            shift: shift.then_some(Keep::Angle { step: 45.0, base: cx.constrain_angle }),
            angles: if cx.smart_guides { cx.construction_angles } else { &[] },
            contact: true,
        }
    }

    /// A curved source cannot make a line-to-line perpendicular or line-to-curve tangent contact.
    pub fn without_contact(mut self) -> Self {
        self.contact = false;
        self
    }

    /// The straight segment from the point `at` to a point being placed (an open path's end
    /// moved with Direct Selection, or the Dimension tool's second Linear point after a first
    /// point that is not on an anchor): the point may
    /// land square to a segment or grazing a curve, but is not held to Shift's angles or the
    /// construction guides through `at`.
    pub fn contact(at: Point) -> Self {
        Self { at, shift: None, angles: &[], contact: true }
    }

    /// A box dragged from its corner or centre `at` (Rectangle, Ellipse, Arc, the grids, and
    /// Artboard, which passes no Shift): Shift keeps the dragged corner on a diagonal, the box a
    /// square.
    pub fn diagonal(at: Point, shift: bool) -> Self {
        Self { at, shift: shift.then_some(Keep::Square), angles: &[], contact: false }
    }

    /// Where Shift puts `p`: none without it.
    pub(super) fn constrained(&self, p: Point) -> Option<Point> {
        let v = p - self.at;
        Some(match self.shift? {
            Keep::Angle { step, base } => self.at + constrain_angle_from(v, step, base),
            Keep::Square => self.at + square(v),
        })
    }

    /// The construction guide through `at` nearest `p`, within `tol` of it (and `p` farther than
    /// that from `at`, where every guide meets): its direction and where `p` lands on it.
    pub(super) fn construction(&self, p: Point, tol: f64) -> Option<(Vec2, Point)> {
        let v = p - self.at;
        if v.hypot() <= tol {
            return None;
        }
        self.angles
            .iter()
            // Counter-clockwise as seen on the y-down page.
            .map(|a| Vec2::new(a.to_radians().cos(), -a.to_radians().sin()))
            .map(|d| (d, self.at + d * v.dot(d)))
            .map(|(d, q)| (d, q, q.distance(p)))
            .filter(|(.., dist)| *dist <= tol)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(d, q, _)| (d, q))
    }
}

/// `d` made square: as long on both axes as on its longer one, each keeping its sign.
pub fn square(d: Vec2) -> Vec2 {
    let s = d.x.abs().max(d.y.abs());
    Vec2::new(s * d.x.signum(), s * d.y.signum())
}

/// Smart Guides for the points a drawing tool places: the Pen's and Curvature tool's anchors,
/// the Pencil's ends, the shape tools' start and dragged corner, the Type tool's click and the
/// Artboard tool's new artboard. Each such tool keeps one and asks it for every point, hovering
/// too, so they all snap alike, and shows its [`Self::guides`].
///
/// The targets ([`Targets::for_drawing`], the art in the window) are gathered once per document
/// state: hovering and pressing gather them again only after the document, the selection, what is
/// left out, the window or the snapping options changed, so a press keeps the targets the hover
/// before it gathered. The drag a press starts keeps them, the document then showing the drag's
/// own previews.
///
/// The Measure and Measure & Inspect tools keep one too, for the ends of a drag only. They do not
/// ask it while hovering. [`Self::measure`] gathers [`Targets::for_measure`] instead, and a press
/// reuses those targets while nothing they depend on changed. It has guides to show only while
/// Snap to Glyph gives guides.
#[derive(Default)]
pub struct DrawSnap {
    /// The targets, and what they were gathered for (none: for one drag only).
    targets: Option<(Option<SnapKey>, PointSnap)>,
    guides: Vec<Overlay>,
}

/// What a [`DrawSnap`]'s targets were gathered for: the document state, the art left out, the
/// window and every option [`PointSnap::new`] reads.
#[derive(PartialEq)]
struct SnapKey {
    revision: (u64, u64),
    exclude: Vec<NodeId>,
    screen: Option<ScreenFrame>,
    view: [bool; 8],
    /// The Snap to Glyph options while it gives guides.
    snap_to_glyph: Option<GlyphSnap>,
    style: GuideStyle,
    tolerances: [f64; 2],
}

impl SnapKey {
    fn of(cx: &ToolContext, exclude: &[NodeId]) -> Self {
        Self {
            revision: cx.revision,
            exclude: exclude.to_vec(),
            screen: cx.screen,
            view: [
                cx.smart_guides,
                cx.snap_to_point,
                cx.snaps_to_pixel(PixelOp::Drawing),
                cx.snap_to_grid,
                cx.guides,
                cx.snap_tangent,
                cx.snap_perpendicular,
                cx.snap_to_stroke_edges,
            ],
            snap_to_glyph: (cx.snap_to_glyph && cx.smart_guides && cx.alignment_guides).then_some(cx.glyph_snap),
            style: GuideStyle::of(cx),
            tolerances: [cx.snapping_tolerance, cx.snap_tolerance],
        }
    }
}

/// Every setting that can move a snapped drawn point besides the document: the window and the
/// zoom, the options and tolerances [`SnapKey`] holds except the guides' color and labels, and
/// the construction guides' angles a [`Leave::segment`] follows. A tool that keeps a hover's
/// snapped point compares two of these to see whether a click would still snap the same way.
#[derive(PartialEq)]
pub(crate) struct SnapSettings {
    screen: Option<ScreenFrame>,
    zoom: f64,
    view: [bool; 8],
    snap_to_glyph: Option<GlyphSnap>,
    alignment_lines: bool,
    tolerances: [f64; 2],
    angles: &'static [f64],
}

impl SnapSettings {
    pub(crate) fn of(cx: &ToolContext) -> Self {
        let SnapKey { screen, view, snap_to_glyph, style, tolerances, .. } = SnapKey::of(cx, &[]);
        Self { screen, zoom: cx.zoom, view, snap_to_glyph, alignment_lines: style.lines, tolerances, angles: cx.construction_angles }
    }
}

/// The part of the document the window shows (none headless: all of it).
pub(super) fn visible(cx: &ToolContext) -> Option<Rect> {
    let s = cx.screen?;
    let (w, h) = s.size;
    Some(Rect::from_points(s.at(0.0, 0.0), s.at(w, h)).union_pt(s.at(w, 0.0)).union_pt(s.at(0.0, h)))
}

impl DrawSnap {
    /// Whether the last hover or press still has the current targets, without gathering the art
    /// again. A caller caching the snapped point can use this before reusing it for a cursor.
    pub(crate) fn is_current(&self, cx: &ToolContext, exclude: &[NodeId]) -> bool {
        self.targets.as_ref().is_some_and(|(key, _)| key.as_ref() == Some(&SnapKey::of(cx, exclude)))
    }

    /// Snap the pointer hovering at `p` (the art but `exclude` as targets, the anchors of
    /// `exclude` still pulling), reusing the targets while nothing they depend on changed.
    pub fn hover(&mut self, cx: &ToolContext, p: Point, exclude: &[NodeId], from: Option<&Leave>) -> Point {
        self.gather_unless_current(cx, exclude);
        self.snap(cx, p, from, None)
    }

    /// Snap the point pressed at `p`, reusing the targets the last hover or press gathered while
    /// nothing they depend on changed: the drag that follows keeps them ([`Self::drag`]).
    pub fn press(&mut self, cx: &ToolContext, p: Point, exclude: &[NodeId], from: Option<&Leave>) -> Point {
        self.gather_unless_current(cx, exclude);
        self.snap(cx, p, from, None)
    }

    /// Snap an end of a measurement at `p` ([`Targets::for_measure`]), reusing the targets while
    /// nothing they depend on changed, so a drag lays out the type once. With Snap to Glyph giving
    /// no guides, [`Self::guides`] stays empty.
    pub fn measure(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Point {
        let key = SnapKey::of(cx, &[]);
        let glyphs = key.snap_to_glyph.is_some();
        if self.targets.as_ref().is_none_or(|(k, _)| k.as_ref() != Some(&key)) {
            let snap = PointSnap::new(cx, || Targets::for_measure(cx.doc, visible(cx), key.snap_to_glyph).with_stroke_edges(cx, &[], visible(cx)));
            self.targets = Some((Some(key), snap));
        }
        let q = self.snap(cx, p, from, None);
        if !glyphs {
            self.guides.clear();
        }
        q
    }

    /// Snap the point pressed at `p` onto the art's anchors and paths alone, within the Smart
    /// Guides snapping tolerance (the Knife's straight cut). The targets serve this press only.
    pub fn press_on_paths(&mut self, cx: &ToolContext, p: Point) -> Point {
        let mut targets = Targets::for_drawing(cx.doc, &[], visible(cx), None);
        // This direct press bypasses PointSnap::new: pixels already win, so
        // avoid evaluating a stroke view that this drawing operation cannot use.
        if !cx.snaps_to_pixel(PixelOp::Drawing) {
            targets = targets.with_stroke_edges(cx, &[], visible(cx));
        }
        let targets = targets.styled(cx).anchors_and_paths();
        self.targets = Some((None, PointSnap { targets: Some((targets, cx.snapping_tolerance)), op: PixelOp::Drawing, edges: None }));
        self.snap(cx, p, None, None)
    }

    /// Gather `targets` other than the art for the drag a press starts (a point being dragged
    /// leaves itself out); the next hover gathers its own again.
    pub fn hold(&mut self, cx: &ToolContext, targets: impl FnOnce() -> Targets) {
        self.targets = Some((None, PointSnap::new(cx, targets)));
        self.guides.clear();
    }

    /// Snap to Tangent for a circle drawn around `center`, its radius `r` set by the pointer at `p`
    /// through the dragged `corner` (where [`Self::drag`] put it): the radius, within the Smart
    /// Guides snapping tolerance of `r`, at which the circle touches nearby art
    /// ([`Targets::tangent_radius`]), its guides replacing the last snap's. None, the guides kept,
    /// with Smart Guides or Snap to Tangent off, pixels or the grid snapping instead (each read
    /// again on every move, as [`PointSnap::snap_from`] reads pixels and the grid), nothing in
    /// reach, or an anchor, center or crossing in reach of `p` or at `corner`.
    pub fn circle_radius(&mut self, cx: &ToolContext, center: Point, p: Point, corner: Point, r: f64) -> Option<f64> {
        let Some((_, PointSnap { targets: Some((t, tol)), op, .. })) = &self.targets else { return None };
        if !cx.smart_guides || !cx.snap_tangent || cx.snaps_to_pixel(*op) || cx.snap_to_grid {
            return None;
        }
        let (radius, guides) = t.tangent_radius(center, p, corner, r, cx.tol(*tol))?;
        self.guides = guides;
        Some(radius)
    }

    /// Snap `p`, dragged since the press, with the targets the press gathered.
    pub fn drag(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Point {
        self.drag_with_stroke_minimum(cx, p, from, None)
    }

    /// Keep an initial shape's constrained painted contact far enough from its start to begin.
    pub(crate) fn drag_with_stroke_minimum(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>, minimum: Option<f64>) -> Point {
        if self.targets.is_none() {
            self.gather(cx, SnapKey::of(cx, &[]));
        }
        self.snap(cx, p, from, minimum)
    }

    /// How far from `p` the nearest Smart Guides point (an anchor or a center) or crossing of the
    /// targets lies, when one is within the snapping tolerance: none otherwise, and none while
    /// pixels or the grid snap instead.
    pub(crate) fn point_within_reach(&self, cx: &ToolContext, p: Point) -> Option<f64> {
        let Some((_, PointSnap { targets: Some((t, tol)), .. })) = &self.targets else { return None };
        if !cx.smart_guides {
            return None;
        }
        let tol = cx.tol(*tol);
        let point = t.nearest_point(p, tol).map(|(q, _)| q.distance(p));
        let crossing = t.crossing(p, tol).map(|q| q.distance(p));
        match (point, crossing) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether `q`, where a point at `p` snapped to, is the nearest Smart Guides point (an anchor or
    /// a center) or the nearest crossing of the targets within the snapping tolerance of `p`.
    pub(crate) fn snapped_to_point(&self, cx: &ToolContext, p: Point, q: Point) -> bool {
        let Some((_, PointSnap { targets: Some((t, tol)), .. })) = &self.targets else { return false };
        if !cx.smart_guides {
            return false;
        }
        let tol = cx.tol(*tol);
        let at = |a: Point| a.distance(q) <= 1e-9 * tol.max(1.0);
        t.nearest_point(p, tol).is_some_and(|(a, _)| at(a)) || t.crossing(p, tol).is_some_and(at)
    }

    /// Whether a point at `p` leaving `from` lands on one of the targets the last hover or press
    /// gathered ([`Targets::snap_hit`]), whether or not its guides show. False with Smart Guides
    /// off, with no targets, and while pixels or the grid snap instead.
    pub(crate) fn lands_on_target(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> bool {
        let Some((_, PointSnap { targets: Some((t, tol)), op, .. })) = &self.targets else { return false };
        cx.smart_guides && !cx.snaps_to_pixel(*op) && !cx.snap_to_grid && t.snap_hit(p, from, cx.tol(*tol)).2
    }

    /// The guides of the last snap.
    pub fn guides(&self) -> &[Overlay] {
        &self.guides
    }

    /// Hide the guides (the gesture ended).
    pub fn clear(&mut self) {
        self.guides.clear();
    }

    /// Replace the guides with one label `text` at `p`, for a point a tool placed by a rule of its
    /// own (an anchor or a path it found itself). The label uses the style of the targets the last
    /// snap gathered. No label shows when Smart Guides or Anchor/Path Labels are off (Snap to Point
    /// alone gathers targets without labels), or when the last snap gathered no targets.
    pub(crate) fn label(&mut self, p: Point, text: &str) {
        self.guides = match &self.targets {
            Some((_, PointSnap { targets: Some((t, _)), .. })) => t.label(p, text).into_iter().collect(),
            _ => vec![],
        };
    }

    /// Gather the targets for the art but `exclude` unless the last hover or press gathered them
    /// for the same [`SnapKey`].
    fn gather_unless_current(&mut self, cx: &ToolContext, exclude: &[NodeId]) {
        let key = SnapKey::of(cx, exclude);
        if self.targets.as_ref().is_none_or(|(k, _)| k.as_ref() != Some(&key)) {
            self.gather(cx, key);
        }
    }

    fn gather(&mut self, cx: &ToolContext, key: SnapKey) {
        let snap = PointSnap::new(cx, || {
            Targets::for_drawing(cx.doc, &key.exclude, visible(cx), key.snap_to_glyph).with_stroke_edges(cx, &key.exclude, visible(cx))
        });
        self.targets = Some((Some(key), snap));
    }

    fn snap(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>, minimum: Option<f64>) -> Point {
        let (q, guides) = match &self.targets {
            Some((_, t)) => t.snap_from_with_stroke_minimum(cx, p, from, minimum),
            None => (p, vec![]),
        };
        self.guides = guides;
        q
    }
}

/// Snapping for a dragged direction handle: Shift keeps it at 45° steps round its anchor, else it
/// snaps as a drawn point does ([`DrawSnap`]). The targets ([`Targets::for_handle`]) are gathered
/// on the first move that needs them and kept for the rest of the drag.
#[derive(Default)]
pub struct HandleSnap(pub(crate) DrawSnap);

impl HandleSnap {
    /// Where the handle of anchor `ai` of subpath `si` of path `id` goes with the pointer at `p`,
    /// and the guides showing why.
    pub fn snap(&mut self, cx: &ToolContext, handle: (NodeId, usize, usize), p: Point, shift: bool) -> (Point, Vec<Overlay>) {
        self.snap_excluding(cx, handle, p, shift, &[handle.0])
    }

    /// The same handle snap, leaving out the paint of every path the gesture reshapes.
    /// Their fixed anchors remain ordinary targets; only the optical channel excludes them.
    pub(crate) fn snap_excluding(
        &mut self,
        cx: &ToolContext,
        (id, si, ai): (NodeId, usize, usize),
        p: Point,
        shift: bool,
        moving: &[NodeId],
    ) -> (Point, Vec<Overlay>) {
        // A path's anchor, or one of type on a path's path (#3565), in document space.
        let anchor = cx.doc.node(id).and_then(|n| match &n.kind {
            vectorcraft_doc::NodeKind::Text(t) => t.type_path()?.subpaths.get(si)?.anchors.get(ai).copied(),
            _ => n.path_data()?.subpaths.get(si)?.anchors.get(ai).copied(),
        });
        if shift && let Some(a) = anchor {
            return (a.p + constrain_angle_from(p - a.p, 45.0, cx.constrain_angle), vec![]);
        }
        if self.0.targets.is_none() {
            self.0.hold(cx, || Targets::for_handle(cx.doc, id).with_stroke_edges(cx, moving, None));
        }
        let q = self.0.drag(cx, p, None);
        (q, self.0.guides().to_vec())
    }
}

/// Snap a picked point (a transform tool's reference point) to the nearest anchor or centre of the
/// selection or of the object under the pointer, when Snap to Point or Smart Guides is on.
pub fn snap_pick(cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
    PickSnap::default().snap(cx, p)
}

/// Transform reference-point hover keeps the expensive contour channel while
/// its actual roots/document/live inputs/view/options stay unchanged. Hit tests and legacy
/// nearby points remain cheap per pointer, and the pointer is NOT a cache key.
#[derive(Default)]
pub(crate) struct PickSnap {
    /// Layout and plug-in inputs shared by both slots. A change discards the view as well as its contours.
    live: Option<u64>,
    /// One detached paint view per authoritative document identity/revision, independent of hits.
    view: Option<((u64, u64), std::sync::Arc<vectorcraft_doc::Document>)>,
    contours: Option<(SnapKey, Vec<NodeId>, std::sync::Arc<super::stroke::Contours>)>,
}

impl PickSnap {
    pub(crate) fn snap(&mut self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
        if !(cx.snap_to_point || cx.smart_guides) {
            self.live = None;
            self.view = None;
            self.contours = None;
            return (p, vec![]);
        }
        let tol = if cx.smart_guides { cx.snap_tol() } else { cx.tol(cx.snap_tolerance) };
        let mut roots = cx.selection.objects.clone();
        roots.extend(hit_test(cx.doc, p, HitOptions { tol, skip_guides: false, ..cx.hit_options() }).map(|h| h.leaf));
        let near = Rect::new(p.x - tol, p.y - tol, p.x + tol, p.y + tol);
        let mut targets = Targets::points_near(cx.doc, &roots, near).styled(cx);
        if cx.smart_guides && cx.snap_to_stroke_edges && !cx.snap_to_grid && !cx.snaps_to_pixel(PixelOp::Drawing) {
            // Legacy points preserve selection + hit order, including tie
            // priority. Only this new channel's cache uses a normalized set.
            let mut contour_roots = roots.clone();
            contour_roots.sort_unstable();
            contour_roots.dedup();
            let key = SnapKey::of(cx, &[]);
            let live = vectorcraft_doc::hit::live_inputs();
            if self.live != Some(live) {
                self.view = None;
                self.contours = None;
                // Keep the inputs from before evaluation. If they change while it runs, the
                // next hover invalidates both slots instead of blessing them with a new stamp.
                self.live = Some(live);
            }
            if self.view.as_ref().is_some_and(|(revision, _)| *revision != cx.revision) {
                self.view = None;
            }
            if self.contours.as_ref().is_none_or(|(old, old_roots, _)| *old != key || *old_roots != contour_roots) {
                let contours = if contour_roots.is_empty() {
                    super::stroke::Contours::default()
                } else {
                    let (_, view) =
                        self.view.get_or_insert_with(|| (cx.revision, std::sync::Arc::new(vectorcraft_effects::stroke_paint_view(cx.doc))));
                    super::stroke::gather_from_view(cx, view, &[], visible(cx), Some(&contour_roots))
                };
                self.contours = Some((key, contour_roots, std::sync::Arc::new(contours)));
            }
            if let Some((_, _, contours)) = &self.contours {
                targets.stroke_contours = std::sync::Arc::clone(contours);
                targets.stroke_points = true;
            }
        } else {
            self.live = None;
            self.view = None;
            self.contours = None;
        }
        targets.snap_point(p, tol)
    }
}

/// Distance Guides (Smart Guides → Invoke Distance Guides): how far the selection's bounds `from`
/// lie from `to` along each axis, as measured lines ([`Overlay::Distance`]) labelled with their
/// lengths in the General unit. Along an axis on which the two lie apart, one line spans the gap
/// between their facing edges; along one on which they overlap, or one holds the other, one line
/// runs between their left (top) edges and one between their right (bottom) edges. An artboard
/// (`artboard`) is always measured edge to edge: the selection's distance from its left, right,
/// top and bottom edges. Each line runs across the middle of where the two overlap on the other
/// axis, else across the selection's middle, with a dashed line from `to`'s edge out to it when it
/// passes beside `to`. Lines of no length are left out.
pub fn distance_guides(cx: &ToolContext, from: Rect, to: Rect, artboard: bool) -> Vec<Overlay> {
    let finite = |r: &Rect| [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite());
    if !finite(&from) || !finite(&to) {
        return vec![];
    }
    let color = cx.smart_guide_color;
    let mut out = Vec::new();
    for x in [true, false] {
        let ((f0, f1), (t0, t1)) = (span(&from, x), span(&to, x));
        let ((g0, g1), (u0, u1)) = (span(&from, !x), span(&to, !x));
        let (lo, hi) = (g0.max(u0), g1.min(u1));
        let across = if lo <= hi { (lo + hi) / 2.0 } else { (g0 + g1) / 2.0 };
        let pt = |u: f64, c: f64| if x { Point::new(u, c) } else { Point::new(c, u) };
        // Each measured line: from the selection's edge to `to`'s.
        let lines: Vec<(f64, f64)> = match (artboard, f1 <= t0, t1 <= f0) {
            (false, true, _) => vec![(f1, t0)],
            (false, _, true) => vec![(f0, t1)],
            _ => vec![(f0, t0), (f1, t1)],
        };
        for (fu, tu) in lines {
            let length = (tu - fu).abs();
            if length <= 1e-9 {
                continue;
            }
            out.push(Overlay::Distance { a: pt(fu, across), b: pt(tu, across), text: cx.len(length), color });
            let on_edge = across.clamp(u0, u1);
            if on_edge != across {
                out.push(Overlay::Line { a: pt(tu, on_edge), b: pt(tu, across), color, dashed: true });
            }
        }
    }
    out
}

#[cfg(test)]
mod pick_cache_tests {
    use super::*;
    use crate::testutil::{cx, paint};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node, Selection};

    fn scene() -> (Document, Selection, NodeId) {
        let mut doc = Document::new(500.0, 500.0);
        let layer = doc.layers[0].id;
        let selected = doc.alloc_id();
        let other = doc.alloc_id();
        for (id, x) in [(selected, 100.0), (other, 300.0)] {
            let path = vectorcraft_geom::shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0));
            let appearance = Appearance::basic(
                vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::WHITE),
                vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
                10.0,
            );
            doc.insert(Some(layer), 0, Node::path(id, path, appearance)).unwrap();
        }
        (doc, Selection { objects: vec![selected], ..Default::default() }, other)
    }

    fn view(snap: &PickSnap) -> Arc<Document> {
        Arc::clone(&snap.view.as_ref().unwrap().1)
    }

    fn contours(snap: &PickSnap) -> Arc<super::super::stroke::Contours> {
        Arc::clone(&snap.contours.as_ref().unwrap().2)
    }

    fn check_roots(snap: &mut PickSnap, cx: &ToolContext, other: NodeId) -> Arc<Document> {
        let mut first_view = None;
        let mut previous_contours = None;
        for hit_other in [false, false, true, true, false] {
            let at = if hit_other { Point::new(407.0, 150.0) } else { Point::new(250.0, 260.0) };
            let hit = hit_test(cx.doc, at, HitOptions { tol: cx.snap_tol(), skip_guides: false, ..cx.hit_options() }).map(|h| h.leaf);
            assert_eq!(hit, hit_other.then_some(other), "the real hit, not selection mutation, must change the roots");
            let actual = snap.snap(cx, at);
            assert_eq!(actual.0, if hit_other { Point::new(405.0, 150.0) } else { at });
            assert_eq!(actual, PickSnap::default().snap(cx, at), "reuse must preserve contacts and guides");
            let mut expected = cx.selection.objects.clone();
            expected.extend(hit);
            expected.sort_unstable();
            expected.dedup();
            assert_eq!(snap.contours.as_ref().unwrap().1, expected);
            if let Some((roots, old)) = &previous_contours {
                assert_eq!(Arc::ptr_eq(old, &contours(snap)), *roots == expected, "only root transitions rebuild contours");
            }
            previous_contours = Some((expected, contours(snap)));
            let initial = first_view.get_or_insert_with(|| view(snap));
            assert!(Arc::ptr_eq(initial, &view(snap)), "hit-root transitions must reuse the evaluated view");
        }
        first_view.unwrap()
    }

    fn check_options(snap: &mut PickSnap, cx: &ToolContext, initial: &Arc<Document>) {
        let at = Point::new(407.0, 150.0);
        let previous = contours(snap);
        let screen = ScreenFrame { origin: Point::new(1000.0, 1000.0), right: Vec2::new(1.0, 0.0), down: Vec2::new(0.0, 1.0), size: (100.0, 100.0) };
        let outside = ToolContext { screen: Some(screen), ..*cx };
        assert_eq!(snap.snap(&outside, at).0, at, "the new viewport excludes the contour");
        assert!(!Arc::ptr_eq(&previous, &contours(snap)), "viewport changes rebuild filtered contours");
        assert!(Arc::ptr_eq(initial, &view(snap)), "viewport must not rebuild the evaluated view");
        assert_eq!(snap.snap(cx, at).0, Point::new(405.0, 150.0));
        let previous = contours(snap);
        let options = ToolContext { snap_tangent: !cx.snap_tangent, ..*cx };
        assert_eq!(snap.snap(&options, at), PickSnap::default().snap(&options, at));
        assert!(!Arc::ptr_eq(&previous, &contours(snap)), "option changes retain the full contour key");
        assert!(Arc::ptr_eq(initial, &view(snap)));
    }

    fn check_inactive(snap: &mut PickSnap, cx: &ToolContext) {
        let at = Point::new(407.0, 150.0);
        for inactive in [
            ToolContext { smart_guides: false, snap_to_point: false, ..*cx },
            ToolContext { snap_to_stroke_edges: false, ..*cx },
            ToolContext { snap_to_grid: true, ..*cx },
            ToolContext { snap_to_pixel: true, pixel_snap: crate::PixelSnap { drawing: true, ..cx.pixel_snap }, ..*cx },
        ] {
            let previous = view(snap);
            snap.snap(&inactive, at);
            assert!(snap.view.is_none() && snap.contours.is_none(), "inactive channels release both cache slots");
            assert_eq!(snap.snap(cx, at).0, Point::new(405.0, 150.0));
            assert!(!Arc::ptr_eq(&previous, &view(snap)), "reactivation builds a new view");
        }
    }

    #[test]
    fn review_4625303961_pick_roots_reuse_one_revision_view() {
        let _inputs = crate::testutil::steady_layout_inputs();
        let (doc, selection, other) = scene();
        let original = doc.clone();
        let paint = paint();
        let cx = ToolContext { revision: (900, 1), snap_to_stroke_edges: true, snapping_tolerance: 4.0, ..cx(&doc, &selection, &paint) };
        let mut snap = PickSnap::default();
        let empty_selection = Selection::default();
        let blank = ToolContext { revision: (900, 0), selection: &empty_selection, ..cx };
        let at = Point::new(250.0, 260.0);
        assert!(hit_test(blank.doc, at, HitOptions { tol: blank.snap_tol(), skip_guides: false, ..blank.hit_options() }).is_none());
        assert_eq!(snap.snap(&blank, at).0, at);
        assert!(snap.view.is_none(), "blank hover with no roots must not allocate an evaluated view");
        let initial = check_roots(&mut snap, &cx, other);
        check_options(&mut snap, &cx, &initial);
        let revised = ToolContext { revision: (900, 2), ..cx };
        assert_eq!(snap.snap(&revised, Point::new(407.0, 150.0)).0, Point::new(405.0, 150.0));
        assert!(!Arc::ptr_eq(&initial, &view(&snap)), "a new revision replaces the evaluated view");
        check_inactive(&mut snap, &revised);
        assert_eq!(doc, original, "query evaluation must leave the source document intact");
        for layer in &doc.layers {
            layer.walk(&mut |node| assert!(node.extras().query_origin.0.is_none()));
        }
    }
    /// A kept reference-point hover follows real font-layout changes without changing the document.
    #[test]
    fn review_7909_pick_rebuilds_from_actual_layout_inputs() {
        use vectorcraft_doc::{CharStyle, CompositeFont, NodeKind, TextObject};
        use vectorcraft_geom::{PathSeg, Shape};
        use vectorcraft_text::FontDb;

        let _inputs = crate::testutil::changing_layout_inputs();
        // This is the exact production Session::new registration, using the real evaluator and its
        // real input generations. The first registration wins; no test counter or callback override.
        vectorcraft_doc::hit::set_live_art(vectorcraft_effects::expand_live, || {
            let mut h = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&(vectorcraft_text::layout_inputs(), vectorcraft_effects::plugin_revision()), &mut h);
            std::hash::Hasher::finish(&h)
        });
        const FAMILY: &str = "Review4730228970 layout font";
        let db = FontDb::global();
        let _steady = vectorcraft_text::test_fonts::steady_fonts(db);
        struct Restore(Option<CompositeFont>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let db = FontDb::global();
                if let Some(font) = &self.0 {
                    db.set_composite_font(font);
                } else {
                    db.remove_composite_font(FAMILY);
                }
            }
        }
        let _restore = Restore(db.composite_font(FAMILY).map(|font| (*font).clone()));
        let mut font = CompositeFont::new(FAMILY, "Source Sans 3", "Regular");
        db.set_composite_font(&font);
        let mut doc = Document::new(1000.0, 800.0);
        let id = doc.alloc_id();
        let stroke_paint = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 0.0, 0.0));
        let style = CharStyle {
            font_family: FAMILY.into(),
            size: 160.0,
            fill: vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
            stroke: stroke_paint.clone(),
            stroke_width: 8.0,
            ..CharStyle::default()
        };
        let mut text = TextObject::point(Point::ZERO, "H", style);
        // A non-similarity actually materializes the glyph and its stroke in the retained view.
        text.xf = Affine::new([2.0, 0.0, 0.35, 1.0, 150.0, 300.0]);
        doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
        let original = doc.clone();
        let old_art = vectorcraft_effects::outline_text(doc.node(id).unwrap()).unwrap();
        let mut probes = vec![];
        old_art.walk(&mut |node| {
            // Non-similarity outline_text materializes the red run stroke as its own filled band.
            // Sample that actual painted boundary, never the black glyph fill's centreline.
            if node.appearance.stroke().is_none()
                && node.appearance.fill_paint() == stroke_paint
                && let Some(path) = node.path_data()
            {
                let band = path.to_bezpath();
                for segment in band.segments() {
                    if let PathSeg::Line(line) = segment {
                        let tangent = line.p1 - line.p0;
                        let len = tangent.hypot();
                        if len > 12.0 {
                            let middle = line.p0.midpoint(line.p1);
                            let normal = Vec2::new(-tangent.y, tangent.x) * (0.75 / len);
                            let probe = if band.winding(middle + normal) == 0 { middle + normal } else { middle - normal };
                            if band.winding(probe) == 0 {
                                probes.push(probe);
                            }
                        }
                    }
                }
            }
        });
        assert!(!probes.is_empty(), "CONTROL: the first-party H has an actual filled stroke band with outward probes");
        let selection = Selection { objects: vec![id], ..Default::default() };
        let paint = paint();
        let c = ToolContext { revision: (4730228970, 1), snap_to_stroke_edges: true, snapping_tolerance: 1.5, ..cx(&doc, &selection, &paint) };
        let off = ToolContext { snap_to_stroke_edges: false, ..c };
        let mut kept = PickSnap::default();
        let old: Vec<_> = probes.iter().map(|&at| (at, kept.snap(&c, at), PickSnap::default().snap(&off, at).0)).collect();
        assert!(
            old.iter().any(|(at, hit, legacy)| *legacy == *at
                && hit.0.distance(*at) > 0.25
                && hit.1.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "stroke edge"))),
            "CONTROL: an outward probe actually snaps to the original painted boundary, independently of legacy points"
        );
        let initial_view = view(&kept);
        let initial_contours = contours(&kept);
        let inputs = vectorcraft_doc::hit::live_inputs();
        assert_ne!(inputs, 0, "CONTROL: actual live-input callback is registered");
        font.parts.roman.size = 125.0;
        assert!(db.set_composite_font(&font));
        assert_ne!(vectorcraft_doc::hit::live_inputs(), inputs, "CONTROL: a real font-layout mutation, not a fake cache stamp");
        let mut fresh = PickSnap::default();
        let (at, expected) = old
            .into_iter()
            .find_map(|(at, old, legacy)| {
                let now = fresh.snap(&c, at);
                (legacy == at && old.0.distance(at) > 0.25 && now.0 == at).then_some((at, now))
            })
            .expect("CONTROL: changing the real H's size moves an old stroke contour away from a probe");
        assert_eq!(kept.snap(&c, at), expected, "a cached hover must agree with a fresh actual evaluation after layout changes");
        assert!(!Arc::ptr_eq(&initial_view, &view(&kept)) && !Arc::ptr_eq(&initial_contours, &contours(&kept)));
        let next_view = view(&kept);
        let next_contours = contours(&kept);
        assert_eq!(kept.snap(&c, at), expected);
        assert!(Arc::ptr_eq(&next_view, &view(&kept)) && Arc::ptr_eq(&next_contours, &contours(&kept)), "unchanged real inputs retain both slots");
        assert_eq!(doc, original, "the source Document and its revision never changed");
    }
}
