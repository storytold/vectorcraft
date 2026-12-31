use std::collections::HashSet;

use vectorcraft_doc::hit::hit_test_visible;

use super::targets::{PIXEL_ALIGNED, ShownTargets, SnapHit, Targets, is_whole, span};
use super::{
    Affine, GlyphSnap, GuideStyle, Handle, HitOptions, Line, NodeId, OrientedBox, Overlay, ParamCurve, ParamCurveDeriv, ParamCurveNearest, PathSeg,
    Point, Rect, ScreenFrame, ToolContext, Vec2, constrain_angle_from, hit_test,
};
use crate::{HoverTarget, PixelOp};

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
pub(crate) fn hold_on_path(path: &craft_geom::PathData, p: Point, reach: f64) -> Option<Point> {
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
    snap_with(cx, p, || Targets::collect(cx.snap_art(), exclude, None))
}

/// Snap `p` to pixels or the grid when they are on, else to the smart guide `targets`, else (Snap
/// to Point) to their anchors and the ruler guides within the Snap to Point distance.
fn snap_with(cx: &ToolContext, p: Point, targets: impl FnOnce() -> Targets) -> (Point, Vec<Overlay>) {
    PointSnap::new(cx, targets).snap(cx, p)
}

/// Show one short guide per axis where a moved point or edge actually meets a gridline.
pub(crate) fn grid_snap_guides(cx: &ToolContext, points: impl IntoIterator<Item = Point>) -> Vec<Overlay> {
    grid_snap_guides_near(cx, points, None)
}

/// Keep a long snapped edge's mark beside the drag, even with its corners outside the canvas.
pub(crate) fn grid_move_guides(cx: &ToolContext, bounds: Rect, drag: Point) -> Vec<Overlay> {
    let near = Point::new(drag.x.clamp(bounds.x0, bounds.x1), drag.y.clamp(bounds.y0, bounds.y1));
    grid_snap_guides_near(cx, [bounds.origin(), Point::new(bounds.x1, bounds.y1)], Some(near))
}

pub(super) fn aligned_grid_line(value: f64, step: f64) -> Option<f64> {
    let line = craft_geom::snap::snap_to_grid(value, step, 0.0);
    ((value - line).abs() <= step * 1e-8).then_some(line)
}

fn grid_snap_guides_near(cx: &ToolContext, points: impl IntoIterator<Item = Point>, near: Option<Point>) -> Vec<Overlay> {
    let step = cx.grid_step();
    if !cx.snap_to_grid || !cx.alignment_guides || !step.is_finite() || step <= 0.0 {
        return vec![];
    }
    let on_grid = |n: f64| aligned_grid_line(n, step).is_some();
    let arm = cx.tol(34.0);
    let visible = |p| {
        cx.screen
            .is_none_or(|screen| screen.to_screen(p).is_some_and(|(x, y)| (0.0..=screen.size.0).contains(&x) && (0.0..=screen.size.1).contains(&y)))
    };
    let mut vertical = None;
    let mut horizontal = None;
    let prefer = |current: &mut Option<(Point, Vec2)>, p: Point, arm: Vec2| {
        if current.is_none_or(|(q, _)| !visible(q) && visible(p)) {
            *current = Some((p, arm));
        }
    };
    for p in points {
        if on_grid(p.x) {
            prefer(&mut vertical, Point::new(p.x, near.map_or(p.y, |near| near.y)), Vec2::new(0.0, arm));
        }
        if on_grid(p.y) {
            prefer(&mut horizontal, Point::new(near.map_or(p.x, |near| near.x), p.y), Vec2::new(arm, 0.0));
        }
    }
    [vertical, horizontal]
        .into_iter()
        .flatten()
        .map(|(p, arm)| Overlay::GridSnapGuide { a: p - arm, b: p + arm, color: cx.smart_guide_color })
        .collect()
}

/// Snapping for a dragged point, its targets gathered once (when the drag begins): what
/// [`snap_draw`] does for a point at a time.
pub struct PointSnap {
    /// The smart guide targets, or with Smart Guides off those of Snap to Point, and how near (in
    /// screen pixels) they pull; none with pixels or the grid snapping instead, or nothing on.
    targets: Option<(ShownTargets, f64)>,
    /// With Snap to Pixel rounding the point and Smart Guides on: the smart guide targets, which
    /// do not pull and only give the guides of what the rounded point or box lines up with.
    pixels: Option<ShownTargets>,
    /// The kind of edit the point serves: whether Snap to Pixel rounds it
    /// ([`ToolContext::snaps_to_pixel`]).
    op: PixelOp,
    /// For a scale with Smart Guides and Use Preview Bounds on: the selection's geometric bounds,
    /// whose edges line up with the other art's geometric bounds while the handle drags the visual
    /// box ([`Self::snap_scale`]).
    edges: Option<OrientedBox>,
    /// With `edges`, and strokes in symbols' art that keep their weight: the part of the visual
    /// box, in the same frame, whose margins scale with the strokes ([`scaling_box`]). None when
    /// all of them do.
    scaling: Option<Rect>,
    /// Whether every resize runs as `object.transform`, whose matrix scales the geometric bounds
    /// as it scales the visual box ([`Self::by_matrix`]).
    by_matrix: bool,
    size_reference: bool,
}

impl PointSnap {
    /// Snapping onto `targets`, which pull within their number of screen pixels.
    fn onto(op: PixelOp, targets: Option<(Targets, f64)>) -> Self {
        let targets = targets.map(|(t, tol)| (ShownTargets::new(t), tol));
        Self { targets, pixels: None, op, edges: None, scaling: None, by_matrix: false, size_reference: false }
    }

    /// The targets that give the guides of a point or box rounded to whole pixels, those that pull
    /// when Snap to Pixel is turned on during the drag: none with Smart Guides off.
    pub(crate) fn pixel_targets(&self, cx: &ToolContext) -> Option<&Targets> {
        let t = self.pixels.as_ref().or(self.targets.as_ref().map(|(t, _)| t));
        t.filter(|_| cx.smart_guides).map(|t| t.of(cx))
    }

    /// The targets `cx` shows, and how near they pull: those gathered, less the ruler guides and
    /// guide objects while they are hidden.
    fn shown(&self, cx: &ToolContext) -> Option<(&Targets, f64)> {
        if !cx.smart_guides && !cx.snap_to_point {
            return None;
        }
        let (t, tol) = self.targets.as_ref()?;
        Some((t.of(cx), *tol))
    }

    /// Snapping for a drawn point.
    pub fn new(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Drawing, targets)
    }

    /// Snapping for a moved point (an anchor, or the selection held by one).
    pub fn moving(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::moving_without_stroke_edges(cx, targets).with_drag_stroke_edges(cx, &cx.selection.objects)
    }

    pub(crate) fn moving_without_stroke_edges(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Moving, targets)
    }

    pub(crate) fn with_stroke_edges(self, cx: &ToolContext, exclude: &[NodeId]) -> Self {
        self.with_stroke_targets(cx, |targets| targets.with_stroke_edges(cx, exclude))
    }

    pub(crate) fn with_drag_stroke_edges(self, cx: &ToolContext, exclude: &[NodeId]) -> Self {
        self.with_stroke_targets(cx, |targets| targets.with_drag_stroke_edges(cx, exclude))
    }

    fn with_stroke_targets(mut self, cx: &ToolContext, gather: impl FnOnce(Targets) -> Targets) -> Self {
        if cx.snaps_to_stroke_edges() {
            self.targets = self.targets.map(|(targets, tol)| (ShownTargets::new(gather(targets.all)), tol));
        }
        self
    }

    /// Snapping for a dragged handle that scales ([`Self::snap_scale`]).
    pub fn scaling(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op(cx, PixelOp::Scaling, targets)
    }

    /// [`Self::scaling`] for a handle of user slice `id`, which is no target of its own resize.
    pub(crate) fn scaling_slice(cx: &ToolContext, id: NodeId, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op_with(cx, PixelOp::Scaling, targets, |t| t.with_slices(cx, &[id]))
    }

    /// [`Self::scaling`] onto `targets` alone, without the slices Snap to Slices adds.
    pub(crate) fn scaling_without_slices(cx: &ToolContext, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op_with(cx, PixelOp::Scaling, targets, |t| t)
    }

    /// [`Self::scaling`] for the selection's bounding box: with Smart Guides and Use Preview
    /// Bounds on, the selection's geometric bounds are the edges that line up.
    pub fn scaling_selection(cx: &ToolContext) -> Self {
        let mut snap = Self::scaling(cx, || Targets::for_scale(cx));
        snap.size_reference = true;
        if (snap.targets.is_some() || snap.pixels.is_some()) && cx.smart_guides && cx.preview_bounds {
            let (shown, ids) = (crate::drawn::shown_selection(cx.doc, cx.selection), crate::select::measurement_ids(cx));
            snap.edges = vectorcraft_effects::preview::box_bounds_with(&shown, &ids, cx.edges_measure(), cx.square_box);
            snap.scaling = snap.edges.filter(|_| !cx.scale_symbol_art_strokes).and_then(|g| scaling_box(cx, &shown, &ids, g.angle));
        }
        snap
    }

    /// The snapping for a tool that resizes the selection with `object.transform`, also while the
    /// drag does not flip the visual box.
    pub(crate) fn by_matrix(self) -> Self {
        Self { by_matrix: true, ..self }
    }

    /// Snapping for a transform tool's dragged reference point: a drawn point's, onto the targets
    /// of [`Targets::for_reference_point`].
    pub(crate) fn reference_point(cx: &ToolContext) -> Self {
        Self::new(cx, || Targets::for_reference_point(cx))
    }

    fn for_op(cx: &ToolContext, op: PixelOp, targets: impl FnOnce() -> Targets) -> Self {
        Self::for_op_with(cx, op, targets, |t| t.with_slices(cx, &[]))
    }

    /// [`Self::for_op`] with `add_slices` adding the user slices to the Smart Guides targets.
    fn for_op_with(cx: &ToolContext, op: PixelOp, targets: impl FnOnce() -> Targets, add_slices: impl FnOnce(Targets) -> Targets) -> Self {
        let pixel = cx.snaps_to_pixel(op);
        let smart = |targets: Targets| {
            // Snap to Point keeps pulling points onto the ruler guides with Smart Guides on (#812).
            let mut t = add_slices(targets.styled(cx));
            (t.tangent, t.perpendicular) = (cx.snap_tangent, cx.snap_perpendicular);
            if cx.snap_to_point { t.with_rulers(cx) } else { t }
        };
        let targets = if pixel {
            let pixels = cx.smart_guides.then(|| ShownTargets::new(smart(targets())));
            return Self { pixels, ..Self::onto(op, None) };
        } else if cx.grid_overrides_snap_targets() {
            None
        } else if cx.smart_guides {
            Some((smart(targets()), cx.snapping_tolerance))
        } else if cx.snap_to_point {
            Some((targets().for_snap_to_point(cx), cx.snap_tolerance))
        } else {
            None
        };
        Self::onto(op, targets)
    }

    /// Where `p` goes, and the guides showing why.
    pub fn snap(&self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
        self.snap_from(cx, p, None)
    }

    /// Where a drawn point `p` leaving `from` goes ([`Targets::snap_from`]), and the guides
    /// showing why. Pixels and the grid round it before Shift turns it onto its angle.
    pub fn snap_from(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> (Point, Vec<Overlay>) {
        let (q, guides, _, _) = self.drawing_hit(cx, p, from);
        (q, guides)
    }

    /// [`Self::snap`], with whether the point landed on a target, pixel or gridline, including one
    /// it already lay on.
    pub(crate) fn snap_hit(&self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>, bool) {
        let (q, guides, held, _) = self.drawing_hit(cx, p, None);
        (q, guides, held.contains(&true))
    }

    /// The snapped point, its guides, and its owner.
    pub(crate) fn snap_onto(&self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>, Option<NodeId>) {
        let (q, guides, _, owner) = self.drawing_hit(cx, p, None);
        (q, guides, owner)
    }

    /// The snapped point, its guides and the axes it holds. A construction line alone
    /// supplies a direction; a slide along it onto artwork also supplies a target.
    fn drawing_hit(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> SnapHit {
        let keep = |q: Point| from.and_then(|f| f.constrained(q)).unwrap_or(q);
        if cx.snaps_to_pixel(self.op) {
            let q = keep(Point::new(p.x.round(), p.y.round()));
            let hit = aligned_grid_line(q.x, 1.0).is_some() && aligned_grid_line(q.y, 1.0).is_some();
            // The rounded point stays put; its guides show only what it lies on or lines up with.
            let guides = self.pixel_targets(cx).filter(|_| hit).map(|t| t.guides_at(q, from, cx.snap_tol()));
            return (q, guides.unwrap_or_default(), [hit; 2], None);
        }
        if cx.snap_to_grid {
            if !cx.grid_overrides_snap_targets()
                && let Some(hit) = self.target_hit(cx, p, from)
            {
                return hit;
            }
            let raw = cx.snap_grid_point(p);
            let q = keep(raw);
            let step = cx.grid_step();
            let hit = aligned_grid_line(q.x, step).is_some() || aligned_grid_line(q.y, step).is_some();
            return (q, grid_snap_guides(cx, [q]), [hit; 2], None);
        }
        match self.shown(cx) {
            Some((t, tol)) => t.drawing_hit(p, from, cx.tol(tol), cx.snaps_to_stroke_edges()),
            None => (keep(p), vec![], [false; 2], None),
        }
    }

    /// Try the preferred artwork targets before a grid-specific fallback.
    pub(crate) fn preferred_target(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Option<(Point, Vec<Overlay>)> {
        if !cx.snap_to_grid || cx.grid_overrides_snap_targets() {
            return None;
        }
        self.target_hit(cx, p, from).map(|(point, guides, _, _)| (point, guides))
    }

    fn target_hit(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Option<SnapHit> {
        let (targets, tolerance) = self.shown(cx)?;
        let hit = targets.drawing_hit(p, from, cx.tol(tolerance), cx.snaps_to_stroke_edges());
        hit.2.contains(&true).then_some(hit)
    }

    /// Snap a bounding-box resize ([`Targets::snap_scale`]) as [`Self::snap`] snaps a point. With
    /// Snap to Pixel on for scaling, the corner or side the handle moves lines up with whole
    /// pixels, and with Snap to Grid on it lines up with a gridline within the grid tolerance.
    /// Grid snaps show a guide when alignment guides are on. A size on whole pixels shows, with
    /// Smart Guides on, the targets on whole pixels it lines up with. Without pixel or grid
    /// snapping, or before the grid with Prioritize Snap Targets Over Grid on, the resize snaps to
    /// the marked size or to the targets [`Self::scaling`] gathered. With Smart Guides and Use
    /// Preview Bounds on, the edges of the selection's geometric bounds line up with the targets,
    /// which are the other art's geometric bounds, while the handle stays on the visual box
    /// (#6436). The margins between the two boxes keep their size, or with Scale Strokes & Effects
    /// on grow as the strokes do ([`Self::snap_edges`]).
    pub fn snap_scale(
        &self,
        cx: &ToolContext,
        bx: &OrientedBox,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
    ) -> (Affine, Vec<Overlay>) {
        let pixel = cx.snaps_to_pixel(PixelOp::Scaling);
        let step = if pixel {
            Some(1.0)
        } else if cx.snap_to_grid {
            Some(cx.grid_step()).filter(|s| s.is_finite() && *s > 0.0)
        } else {
            None
        };
        if cx.snap_to_grid && !pixel && !cx.grid_overrides_snap_targets() {
            let (out, guides, hit) = self.snap_to_targets(cx, bx, handle, a, proportional, from_center);
            if hit {
                return (out, guides);
            }
        }
        if let Some(step) = step {
            let moved = Handle::ALL.map(|h| bx.to_doc() * (a * h.pos(bx.rect)));
            let tolerance = if pixel { step } else { cx.grid_tolerance() };
            let mark = (!pixel && cx.alignment_guides).then(|| (cx.tol(34.0), cx.smart_guide_color));
            let (out, mut guides) = Targets::grid_lines(moved, step, mark).snap_scale(bx, handle, a, proportional, from_center, tolerance);
            if pixel && let Some(t) = self.pixel_targets(cx) {
                // With `edges`, the geometric edge beside a drawn one on a whole pixel lines up too.
                let at = bx.to_doc() * (out * handle.pos(bx.rect));
                let (moves_x, moves_y) = handle.axes();
                let beside = self.edges.is_some() && bx.angle == 0.0;
                let (x, y) = (beside && moves_x && is_whole(at.x), beside && moves_y && is_whole(at.y));
                let t = (&t.on_pixels_or(|_| x, |_| y), PIXEL_ALIGNED);
                guides = self.snap_edges(cx, t, bx, Affine::IDENTITY, handle, out, proportional, from_center).1;
            }
            return (out, guides);
        }
        let (out, guides, _) = self.snap_to_targets(cx, bx, handle, a, proportional, from_center);
        (out, guides)
    }

    /// Snap a resize to the marked size, else to the targets ([`Self::snap_edges`]), and whether
    /// it lands on one of them.
    fn snap_to_targets(
        &self,
        cx: &ToolContext,
        bx: &OrientedBox,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
    ) -> (Affine, Vec<Overlay>, bool) {
        // A drag that flips the visual box (Use Preview Bounds) scales by a matrix, which leaves
        // strokes and effects off the size.
        let [sx, _, _, sy, _, _] = a.as_coeffs();
        if self.size_reference
            && (!cx.preview_bounds || (sx > 0.0 && sy > 0.0))
            && let Some(size) = cx.snap_size_reference
            && let Some((marked, held)) = snap_marked_size(bx.rect, handle, a, proportional, from_center, size, cx.tol(cx.snapping_tolerance))
        {
            let (snapped, mut guides) = self.snap_free_axis(cx, bx, handle, marked, held, from_center);
            if cx.alignment_guides {
                let at = bx.to_doc() * (snapped * handle.pos(bx.rect));
                let fixed = if from_center { bx.rect.center() } else { handle.opposite().pos(bx.rect) };
                guides.push(Overlay::Line { a: bx.to_doc() * fixed, b: at, color: cx.smart_guide_color, dashed: true });
            }
            return (snapped, guides, true);
        }
        let Some((targets, tol)) = self.shown(cx) else { return (a, vec![], false) };
        self.snap_edges(cx, (targets, cx.tol(tol)), bx, Affine::IDENTITY, handle, a, proportional, from_center)
    }

    /// Snap the resize `a` of `bx`, which `hold` has scaled before it, with the edges of the
    /// selection's geometric bounds on the targets ([`Targets::snap_scale_edges`]), or those of
    /// `bx` without them, and whether they land on one. The targets come with how near, in
    /// document units, they pull. The geometric box goes where the command
    /// for the drag puts it: a matrix (`object.transform`) scales it with `bx`, while
    /// `object.setBounds` sizes the visual box, whose margins keep their size or scale with the
    /// strokes ([`stroke_scale`]).
    #[allow(clippy::too_many_arguments)]
    fn snap_edges(
        &self,
        cx: &ToolContext,
        (targets, tol): (&Targets, f64),
        bx: &OrientedBox,
        hold: Affine,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
    ) -> (Affine, Vec<Overlay>, bool) {
        let r = bx.rect;
        let held = OrientedBox { rect: hold.transform_rect_bbox(r), ..*bx };
        let snap = |a, edges| targets.snap_scale_edges_hit(&held, edges, handle, a, proportional, from_center, tol);
        // The geometric box lines up when it turns with the box the handle drags.
        let Some(g) = self.edges.filter(|g| (g.angle - bx.angle).abs() <= 1e-9).map(|g| g.rect) else { return snap(a, None) };
        let scales = |a: Affine| {
            let ([x, _, _, y, _, _], [held_x, _, _, held_y, _, _]) = (a.as_coeffs(), hold.as_coeffs());
            [x * held_x, y * held_y]
        };
        let flips = !scales(a).iter().all(|s| *s > 0.0);
        // A flipping drag runs as a matrix, and in proportion the strokes scale as much as the box.
        if self.by_matrix || (cx.scale_strokes && (flips || (proportional && self.scaling.is_none()))) {
            return snap(a, Some((hold.transform_rect_bbox(g), false)));
        }
        // Margins that keep their size have no place on a flipped box.
        if flips {
            return snap(a, None);
        }
        // The part of the visual box whose margins scale with the strokes; the rest of them stay.
        let part = self.scaling.unwrap_or(r);
        // The held box less its margins at `k` times the strokes, which stay through the resize.
        let with_margins = |k: f64| {
            let n = held.rect;
            let at = |side: f64, geometric: f64, part: f64, visual: f64| side + (geometric - part) * k + (part - visual);
            let (x0, y0) = (at(n.x0, g.x0, part.x0, r.x0), at(n.y0, g.y0, part.y0, r.y0));
            Some((Rect::new(x0, y0, at(n.x1, g.x1, part.x1, r.x1), at(n.y1, g.y1, part.y1, r.y1)), true))
        };
        if !cx.scale_strokes {
            return snap(a, with_margins(1.0));
        }
        let scale_of = |a: Affine| {
            let [x, y] = scales(a);
            stroke_scale(part, g, [r.width() * x - (r.width() - part.width()), r.height() * y - (r.height() - part.height())])
        };
        // The snapped size sets the strokes' scale, and that scale moves the edge that snaps. Each
        // round starts where the round before it snapped, so it stays on the same target.
        let mut k = scale_of(a);
        let mut snapped = snap(a, with_margins(k));
        let at = handle.pos(held.rect);
        for _ in 0..32 {
            let next = scale_of(snapped.0);
            if (next - k).abs() <= 1e-9 * k {
                return snapped;
            }
            k = next;
            snapped = snap(snapped.0, with_margins(k));
            // Rounds that settle move less each time.
            if (snapped.0 * at).distance(a * at) > 4.0 * tol {
                break;
            }
        }
        (a, vec![], false)
    }

    /// `marked` with the axis a marked size leaves free snapped to the targets: a corner whose
    /// width or height is `held` (x, y) resizes the other one as a drag of the side it moves does.
    fn snap_free_axis(
        &self,
        cx: &ToolContext,
        bx: &OrientedBox,
        handle: Handle,
        marked: Affine,
        held: [bool; 2],
        from_center: bool,
    ) -> (Affine, Vec<Overlay>) {
        let side = match (handle, held) {
            (Handle::TopLeft | Handle::TopRight, [true, false]) => Handle::Top,
            (Handle::BottomLeft | Handle::BottomRight, [true, false]) => Handle::Bottom,
            (Handle::TopLeft | Handle::BottomLeft, [false, true]) => Handle::Left,
            (Handle::TopRight | Handle::BottomRight, [false, true]) => Handle::Right,
            _ => return (marked, vec![]),
        };
        let fixed = if from_center { bx.rect.center() } else { handle.opposite().pos(bx.rect) };
        let about = |x: f64, y: f64| Affine::translate(fixed.to_vec2()) * Affine::scale_non_uniform(x, y) * Affine::translate(-fixed.to_vec2());
        let [sx, _, _, sy, _, _] = marked.as_coeffs();
        // The box at its marked size, which the side then resizes along the free axis alone.
        let (hold, free) = if held[0] { (about(sx, 1.0), about(1.0, sy)) } else { (about(1.0, sy), about(sx, 1.0)) };
        let (along, guides, _) = match self.shown(cx) {
            Some((targets, tol)) => self.snap_edges(cx, (targets, cx.tol(tol)), bx, hold, side, free, false, from_center),
            None => (free, vec![], false),
        };
        let [x, _, _, y, _, _] = along.as_coeffs();
        (if held[0] { about(sx, y) } else { about(x, sy) }, guides)
    }
}

/// The visual box of the objects `ids` in `doc`, turned by `angle`, without the strokes in symbols'
/// art: `object.setBounds` scales its margins with the strokes and keeps the rest of the margins.
/// None when nothing keeps a stroke, or for type measured by its glyphs.
fn scaling_box(cx: &ToolContext, doc: &vectorcraft_doc::Document, ids: &[NodeId], angle: f64) -> Option<Rect> {
    let (all, symbols) = (doc.symbol_boxes().with_exact_geometry(), doc.symbol_boxes().with_exact_geometry().without_art_strokes());
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    let nodes = || ids.iter().filter_map(|id| doc.node(*id));
    if nodes().any(|n| vectorcraft_effects::preview::by_glyphs(&all, n, cx.bounds_measure())) {
        return None;
    }
    let measured = |symbols: &vectorcraft_doc::SymbolBoxes| {
        nodes().fold(None, |acc, n| {
            let placed = vectorcraft_doc::hit::placed_within(n);
            craft_geom::union_opt(acc, placed.as_ref().unwrap_or(n).transform_bounds_in(symbols, to_local, true))
        })
    };
    measured(&symbols).filter(|part| measured(&all) != Some(*part))
}

/// How much the strokes grow when `object.setBounds` makes the box `visual` drawn around
/// `geometric` as large as `size` (width, height) with Scale Strokes & Effects on: the mean of the
/// scales its geometry gets, √(x·y), where the margins, which grow as much, take up the rest of
/// the size. An axis along which the geometry is flat does not scale.
fn stroke_scale(visual: Rect, geometric: Rect, size: [f64; 2]) -> f64 {
    let length = [geometric.width(), geometric.height()];
    let margin = [visual.width() - length[0], visual.height() - length[1]];
    // The geometry gets (size - margin·k) / length along each axis that scales.
    let k = match length.map(|l| l > 1e-9) {
        [true, true] => {
            let (a, b, area) = (margin[0] * size[1], margin[1] * size[0], size[0] * size[1]);
            2.0 * area / (a + b + ((a - b).powi(2) + 4.0 * length[0] * length[1] * area).sqrt())
        }
        [false, false] => 1.0,
        [x, _] => {
            let i = if x { 0 } else { 1 };
            2.0 * size[i] / (margin[i] + (margin[i].powi(2) + 4.0 * length[i] * size[i]).sqrt())
        }
    };
    if k.is_finite() && k > 0.0 { k } else { 1.0 }
}

/// Snap the moving handle within the tolerance, preserving flips and its fixed point, with
/// whether the width and the height are settled by it (both when `proportional`).
fn snap_marked_size(
    rect: Rect,
    handle: Handle,
    scale: Affine,
    proportional: bool,
    from_center: bool,
    size: [f64; 2],
    tolerance: f64,
) -> Option<(Affine, [bool; 2])> {
    let fixed = if from_center { rect.center() } else { handle.opposite().pos(rect) };
    let [sx, _, _, sy, _, _] = scale.as_coeffs();
    // A side held in proportion resizes both.
    let (x, y) = if proportional { (true, true) } else { handle.axes() };
    let d = handle.pos(rect) - fixed;
    // The handles on the flat sides of a line have no travel, and the drag leaves its scale at 1.
    if d.hypot() <= 1e-9 {
        return None;
    }
    let (width, height) = (rect.width(), rect.height());
    let candidate = |current: f64, length: f64, target: f64, moving: bool| {
        (moving && length > 0.0 && target > 0.0).then(|| (target / length).copysign(current)).filter(|v| v.is_finite() && v.abs() >= 1e-4)
    };
    let next_x = candidate(sx, width, size[0], x);
    let next_y = candidate(sy, height, size[1], y);
    let distance = |nx: f64, ny: f64| Vec2::new((nx - sx) * d.x, (ny - sy) * d.y).hypot();
    let ([nx, ny], held) = if proportional {
        let nearest = [next_x, next_y]
            .into_iter()
            .flatten()
            .map(|factor| [factor.abs().copysign(sx), factor.abs().copysign(sy)])
            .filter(|[nx, ny]| distance(*nx, *ny) <= tolerance)
            .min_by(|[a, b], [c, d]| distance(*a, *b).total_cmp(&distance(*c, *d)))?;
        (nearest, [true; 2])
    } else {
        let nx = next_x.filter(|v| distance(*v, sy) <= tolerance);
        let ny = next_y.filter(|v| distance(sx, *v) <= tolerance);
        if nx.is_none() && ny.is_none() {
            return None;
        }
        ([nx.unwrap_or(sx), ny.unwrap_or(sy)], [nx.is_some(), ny.is_some()])
    };
    Some((Affine::translate(fixed.to_vec2()) * Affine::scale_non_uniform(nx, ny) * Affine::translate(-fixed.to_vec2()), held))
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
    /// Axes held by the last snap, even when it drew no guides.
    held: [bool; 2],
    /// What the last hover or press landed on; nothing after a drag.
    object: SnappedObject,
    /// Where the last snap put its point.
    landed: Point,
}

/// The object a point snapped to for Smart Guides › Object Highlighting, or that it snapped to none.
#[derive(Default)]
pub(crate) struct SnappedObject(Option<Snapped>);

/// One snap of a hover or a press: what it landed on, and what it holds for.
struct Snapped {
    /// Where the pointer was.
    from: Point,
    /// The owner of the target; none where the point landed on no object.
    owner: Option<NodeId>,
    /// The document's [`ToolContext::revision`].
    revision: (u64, u64),
    settings: SnapSettings,
}

impl SnappedObject {
    /// The owner of the target hit at pointer position `p`; none where the point landed on no object.
    pub(crate) fn new(cx: &ToolContext, p: Point, owner: Option<NodeId>) -> Self {
        Self(Some(Snapped { from: p, owner, revision: cx.revision, settings: SnapSettings::of(cx) }))
    }

    /// Whether a point snapped with the pointer at `p`, and the document revision and snap settings
    /// still match.
    fn is_current(&self, cx: &ToolContext, p: Point) -> bool {
        let same = |s: &Snapped| s.revision == cx.revision && p.distance(s.from) <= cx.tol(0.5) && s.settings == SnapSettings::of(cx);
        self.0.as_ref().is_some_and(same)
    }

    /// The snapped object if the pointer, document revision, and snap settings still match.
    pub(crate) fn at(&self, cx: &ToolContext, p: Point) -> Option<NodeId> {
        let id = self.0.as_ref()?.owner?;
        self.is_current(cx, p).then_some(id)
    }
}

/// What a [`DrawSnap`]'s targets were gathered for: the document state, the art left out, the
/// window and every option [`PointSnap::new`] reads.
#[derive(PartialEq)]
struct SnapKey {
    revision: (u64, u64),
    /// A clipping path's live geometry can change which artwork edges are visible.
    trim: u64,
    /// The fonts, plug-ins and placed files as they were: they shape type, symbol art and the clipping
    /// paths that decide which art shows ([`hover_inputs`](crate::select::hover_inputs)).
    inputs: (u64, u64),
    exclude: Vec<NodeId>,
    screen: Option<ScreenFrame>,
    isolation: Option<NodeId>,
    view: [bool; 12],
    /// The Snap to Glyph options while it gives guides.
    snap_to_glyph: Option<GlyphSnap>,
    style: GuideStyle,
    tolerances: [f64; 2],
    /// Smart Guides › Snapping Scope.
    scope: super::SnapScope,
}

impl SnapKey {
    fn of(cx: &ToolContext, exclude: &[NodeId]) -> Self {
        Self {
            revision: cx.revision,
            trim: vectorcraft_effects::stroke::trim_key(),
            inputs: crate::select::hover_inputs(),
            exclude: exclude.to_vec(),
            screen: cx.screen,
            isolation: cx.isolation,
            view: [
                cx.smart_guides,
                cx.snap_to_point,
                cx.snaps_to_pixel(PixelOp::Drawing),
                cx.snap_to_grid,
                cx.snap_to_grid && cx.force_snap_to_grid,
                cx.grid_overrides_snap_targets(),
                cx.guides_visible,
                cx.snap_tangent,
                cx.snap_perpendicular,
                cx.snap_to_stroke_edges,
                cx.outline,
                cx.snap_to_slices,
            ],
            snap_to_glyph: (cx.snap_to_glyph && cx.smart_guides && cx.alignment_guides).then_some(cx.glyph_snap),
            style: GuideStyle::of(cx),
            tolerances: [cx.snapping_tolerance, cx.snap_tolerance],
            scope: cx.snap_scope,
        }
    }
}

/// Every setting that can move a snapped drawn point besides the document: the window and the
/// zoom, the options and tolerances [`SnapKey`] holds except the guides' color and labels, and
/// the construction guides' angles a [`Leave::segment`] follows. A tool that keeps a hover's
/// snapped point compares two of these to see whether a click would still snap the same way.
#[derive(PartialEq)]
pub(crate) struct SnapSettings {
    /// The fonts, plug-ins and placed files as they were, as in [`SnapKey`].
    inputs: (u64, u64),
    screen: Option<ScreenFrame>,
    zoom: f64,
    isolation: Option<NodeId>,
    view: [bool; 12],
    snap_to_glyph: Option<GlyphSnap>,
    alignment_lines: bool,
    tolerances: [f64; 2],
    angles: &'static [f64],
    scope: super::SnapScope,
}

impl SnapSettings {
    pub(crate) fn of(cx: &ToolContext) -> Self {
        let SnapKey { inputs, screen, isolation, view, snap_to_glyph, style, tolerances, scope, .. } = SnapKey::of(cx, &[]);
        Self {
            inputs,
            screen,
            zoom: cx.zoom,
            isolation,
            view,
            snap_to_glyph,
            alignment_lines: style.lines,
            tolerances,
            angles: cx.construction_angles,
            scope,
        }
    }
}

/// The part of the document the window shows (none headless: all of it).
pub(super) fn visible(cx: &ToolContext) -> Option<Rect> {
    let s = cx.screen?;
    let (w, h) = s.size;
    Some(Rect::from_points(s.at(0.0, 0.0), s.at(w, h)).union_pt(s.at(w, 0.0)).union_pt(s.at(0.0, h)))
}

#[cfg(test)]
thread_local! {
    /// How many times drawing snaps have gathered the art (tests count gathers, not time).
    pub(crate) static DRAWING_GATHERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
        let (q, owner) = self.snap(cx, p, from);
        self.object = SnappedObject::new(cx, p, owner);
        q
    }

    /// Snap the point pressed at `p`, reusing the targets the last hover or press gathered while
    /// nothing they depend on changed: the drag that follows keeps them ([`Self::drag`]).
    pub fn press(&mut self, cx: &ToolContext, p: Point, exclude: &[NodeId], from: Option<&Leave>) -> Point {
        self.gather_unless_current(cx, exclude);
        let (q, owner) = self.snap(cx, p, from);
        self.object = SnappedObject::new(cx, p, owner);
        q
    }

    /// The object the last hover or press landed on, while the pointer is at `p`
    /// ([`crate::Tool::hover_object`]). None after a drag or [`Self::clear`], and when it landed on
    /// no object.
    pub(crate) fn hover_object(&self, cx: &ToolContext, p: Point) -> Option<HoverTarget> {
        self.object.at(cx, p).map(HoverTarget::object)
    }

    /// Where the last hover or press put its point, on an object or not, while the pointer is at `p` and
    /// the document and the snap settings are the same. None after a drag or [`Self::clear`].
    pub(crate) fn landed(&self, cx: &ToolContext, p: Point) -> Option<Point> {
        self.object.is_current(cx, p).then_some(self.landed)
    }

    /// Whether an anchor can lie within `reach` of `q`: false only where the gathered targets rule it
    /// out, so that a hover away from anchors looks for no path end. True when the targets are out of
    /// date or do not hold every anchor.
    pub(crate) fn may_have_anchor_near(&self, cx: &ToolContext, q: Point, reach: f64) -> bool {
        self.targets_around(cx, q, reach).is_none_or(|t| t.has_point_near(q, reach + 1e-6))
    }

    /// [`Self::may_have_anchor_near`] for a segment of one of the paths that `counts`. True also with
    /// Smart Guides off, whose targets hold no segments.
    pub(crate) fn may_have_segment_near(&self, cx: &ToolContext, q: Point, reach: f64, counts: impl Fn(NodeId) -> bool) -> bool {
        self.targets_around(cx, q, reach).is_none_or(|t| !cx.smart_guides || t.has_segment_near(q, reach + 1e-6, counts))
    }

    /// The gathered targets, when they are up to date and none of the art within `reach` of `q` was
    /// left out for the window, the Snapping Scope or the number of targets.
    fn targets_around(&self, cx: &ToolContext, q: Point, reach: f64) -> Option<&Targets> {
        let (Some(key), snap) = self.targets.as_ref()? else { return None };
        let in_window = visible(cx).is_none_or(|window| window.inflate(-reach, -reach).contains(q));
        if !in_window || key.scope != super::SnapScope::default() || !self.is_current(cx, &key.exclude) {
            return None;
        }
        snap.shown(cx).map(|(t, _)| t).or_else(|| snap.pixel_targets(cx)).filter(|t| !t.cut_short)
    }

    /// Where a press at `p` can take a path end: at the pointer, then where the snap puts it. A place
    /// without an anchor within `reach` is left out.
    pub(crate) fn end_places(&self, cx: &ToolContext, p: Point, reach: f64) -> impl Iterator<Item = Point> {
        let landed = self.landed(cx, p).filter(|q| *q != p);
        std::iter::once(p).chain(landed).filter(move |q| self.may_have_anchor_near(cx, *q, reach))
    }

    /// Forget what the last snap landed on: the tool puts the point elsewhere.
    pub(crate) fn forget_object(&mut self) {
        self.object = SnappedObject::default();
    }

    /// Snap an end of a measurement at `p` ([`Targets::for_measure`]), reusing the targets while
    /// nothing they depend on changed, so a drag lays out the type once. With Snap to Glyph giving
    /// no guides, [`Self::guides`] stays empty.
    pub fn measure(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Point {
        let key = SnapKey::of(cx, &[]);
        let glyphs = key.snap_to_glyph.is_some();
        if self.targets.as_ref().is_none_or(|(k, _)| k.as_ref() != Some(&key)) {
            let snap = PointSnap::new(cx, || Targets::for_measure(cx.snap_art(), visible(cx), key.snap_to_glyph));
            self.targets = Some((Some(key), snap));
        }
        let (q, _) = self.snap(cx, p, from);
        if !glyphs {
            self.guides.clear();
        }
        q
    }

    /// Snap the point pressed at `p` onto the art's anchors and paths alone, within the Smart
    /// Guides snapping tolerance (the Knife's straight cut). The targets serve this press only.
    pub fn press_on_paths(&mut self, cx: &ToolContext, p: Point) -> Point {
        let targets = Targets::for_drawing(cx.snap_art(), &[], visible(cx), None).styled(cx).anchors_and_paths();
        self.targets = Some((None, PointSnap::onto(PixelOp::Drawing, Some((targets, cx.snapping_tolerance)))));
        self.snap(cx, p, None).0
    }

    /// Gather `targets` other than the art for the drag a press starts (a point being dragged
    /// leaves itself out); the next hover gathers its own again.
    pub fn hold(&mut self, cx: &ToolContext, targets: impl FnOnce() -> Targets) {
        self.targets = Some((None, PointSnap::new(cx, targets)));
        self.object = SnappedObject::default();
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
        let (_, snap) = self.targets.as_ref()?;
        if !cx.smart_guides || !cx.snap_tangent || cx.snaps_to_pixel(snap.op) || cx.grid_overrides_snap_targets() {
            return None;
        }
        let (t, tol) = snap.shown(cx)?;
        let (radius, guides) = t.tangent_radius(center, p, corner, r, cx.tol(tol))?;
        self.guides = guides;
        Some(radius)
    }

    /// Snap `p`, dragged since the press, with the targets the press gathered.
    pub fn drag(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> Point {
        if self.targets.is_none() {
            self.gather(cx, SnapKey::of(cx, &[]));
        }
        self.snap(cx, p, from).0
    }

    /// After the drawing snap, apply spacing to the free axes of a page-aligned corner drag.
    pub(crate) fn space_corner(&mut self, cx: &ToolContext, targets: &Targets, start: Point, corner: Point) -> Point {
        if !cx.smart_guides || !cx.spacing_guides || !cx.drawing_spacing_guides || cx.snaps_to_pixel(PixelOp::Drawing) || cx.snap_to_grid {
            return corner;
        }
        let (out, gaps) = targets.snap_spacing_corner(start, corner, self.held, cx.tol(cx.snapping_tolerance));
        if out != corner {
            for guide in &mut self.guides {
                match guide {
                    Overlay::Line { b, .. } if *b == corner => *b = out,
                    Overlay::Label { p, .. } if *p == corner => *p = out,
                    _ => {}
                }
            }
        }
        self.guides.extend(gaps);
        out
    }

    /// How far from `p` the nearest Smart Guides point (an anchor, a box corner or a center) or crossing of the
    /// targets lies, when one is within the snapping tolerance: none otherwise, and none while
    /// pixels or the grid snap instead.
    pub(crate) fn point_within_reach(&self, cx: &ToolContext, p: Point) -> Option<f64> {
        let (t, tol) = self.targets.as_ref()?.1.shown(cx)?;
        if !cx.smart_guides {
            return None;
        }
        let tol = cx.tol(tol);
        let point = t.nearest_point(p, tol).map(|(q, _)| q.distance(p));
        let crossing = t.crossing(p, tol).map(|q| q.distance(p));
        match (point, crossing) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether `q`, where a point at `p` snapped to, is the nearest Smart Guides point (an anchor, a
    /// box corner or a center) or the nearest crossing of the targets within the snapping tolerance of `p`.
    pub(crate) fn snapped_to_point(&self, cx: &ToolContext, p: Point, q: Point) -> bool {
        let Some((t, tol)) = self.targets.as_ref().and_then(|(_, snap)| snap.shown(cx)) else { return false };
        if !cx.smart_guides {
            return false;
        }
        let tol = cx.tol(tol);
        let at = |a: Point| a.distance(q) <= 1e-9 * tol.max(1.0);
        t.nearest_point(p, tol).is_some_and(|(a, _)| at(a)) || t.crossing(p, tol).is_some_and(at)
    }

    /// Whether a point at `p` leaving `from` lands on one of the targets the last hover or press
    /// gathered ([`Targets::snap_hit`]), whether or not its guides show. False with Smart Guides
    /// off, with no targets, and while pixels or the grid snap instead.
    pub(crate) fn lands_on_target(&self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> bool {
        let Some((_, snap)) = &self.targets else { return false };
        cx.smart_guides
            && !cx.snaps_to_pixel(snap.op)
            && !cx.grid_overrides_snap_targets()
            && snap.shown(cx).is_some_and(|(t, tol)| {
                let tol = cx.tol(tol);
                t.snap_result(p, from, tol, tol, true, cx.snaps_to_stroke_edges()).2.contains(&true)
            })
    }

    /// Whether the last hover, press or drag landed on a target, including Snap to Point,
    /// pixels and the grid. A construction direction alone does not count as a target.
    pub(crate) fn lands_on_snap_target(&self) -> bool {
        self.held.contains(&true)
    }

    /// The guides of the last snap.
    pub fn guides(&self) -> &[Overlay] {
        &self.guides
    }

    /// Matching artwork edges from the targets the last drawing pass already gathered.
    pub(crate) fn parallel_edge(&self, cx: &ToolContext, a: Point, b: Point) -> Option<[Overlay; 2]> {
        let (_, PointSnap { targets: Some((targets, _)), .. }) = self.targets.as_ref()? else { return None };
        targets.all.parallel_edge(cx, a, b).map(|(_, lines)| lines)
    }

    /// Hide the guides (the gesture ended).
    pub fn clear(&mut self) {
        self.held = [false; 2];
        self.object = SnappedObject::default();
        self.guides.clear();
    }

    /// Replace the guides with one label `text` at `p`, for a point a tool placed by a rule of its
    /// own (an anchor or a path it found itself). The label uses the style of the targets the last
    /// snap gathered. No label shows when Smart Guides or Anchor/Path Labels are off (Snap to Point
    /// alone gathers targets without labels), or when the last snap gathered no targets, whether to
    /// pull the point or to show what it lines up with on a whole pixel.
    pub(crate) fn label(&mut self, p: Point, text: &str) {
        let targets = self.targets.as_ref().and_then(|(_, snap)| snap.targets.as_ref().map(|(t, _)| t).or(snap.pixels.as_ref()));
        self.guides = targets.and_then(|t| t.all.label(p, text)).into_iter().collect();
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
            #[cfg(test)]
            DRAWING_GATHERS.with(|gathers| gathers.set(gathers.get() + 1));
            Targets::for_drawing(cx.snap_art(), &key.exclude, visible(cx), key.snap_to_glyph)
        })
        .with_stroke_edges(cx, &key.exclude);
        self.targets = Some((Some(key), snap));
    }

    fn snap(&mut self, cx: &ToolContext, p: Point, from: Option<&Leave>) -> (Point, Option<NodeId>) {
        let (q, guides, held, owner) = match &self.targets {
            Some((_, t)) => t.drawing_hit(cx, p, from),
            None => (p, vec![], [false; 2], None),
        };
        self.guides = guides;
        self.held = held;
        self.object = SnappedObject::default();
        self.landed = q;
        (q, owner)
    }
}

/// Snapping for a dragged direction handle: Shift keeps it at 45° steps round its anchor, else it
/// snaps as a drawn point does ([`DrawSnap`]). The targets ([`Targets::for_handle`]) are gathered
/// on the first move that needs them and kept for the rest of the drag.
#[derive(Default)]
pub struct HandleSnap {
    draw: DrawSnap,
    at: Option<Point>,
    /// The other anchors with a handle that moves with the dragged one.
    with: Vec<(NodeId, usize, usize)>,
}

impl HandleSnap {
    /// Snapping for a handle whose companions belong to the anchors in `with`.
    pub(crate) fn along(with: Vec<(NodeId, usize, usize)>) -> Self {
        Self { with, ..Self::default() }
    }

    /// Rebuild the snap targets with the dragged anchors at their current position.
    pub(crate) fn reset_at(&mut self, at: Option<Point>) {
        *self = Self { at, ..Self::along(std::mem::take(&mut self.with)) };
    }

    /// Where the handle of anchor `ai` of subpath `si` of path `id` goes with the pointer at `p`,
    /// and the guides showing why.
    pub fn snap(&mut self, cx: &ToolContext, (id, si, ai): (NodeId, usize, usize), p: Point, shift: bool) -> (Point, Vec<Overlay>) {
        let anchor_pos = || {
            crate::drawn::drawn_part(cx.doc, id, |n| match &n.kind {
                vectorcraft_doc::NodeKind::Text(t) => t.type_path().map(std::borrow::Cow::Owned),
                _ => n.path_data().map(std::borrow::Cow::Borrowed),
            })
            .and_then(|path| path.subpaths.get(si)?.anchors.get(ai).map(|a| a.p))
        };
        if shift && let Some(at) = self.at.or_else(anchor_pos) {
            return (at + constrain_angle_from(p - at, 45.0, cx.constrain_angle), vec![]);
        }
        if self.draw.targets.is_none() {
            self.draw.hold(cx, || {
                // A move preview can change the path's anchor indexes.
                let path_doc = if self.at.is_some() { cx.interaction_doc.unwrap_or(cx.doc) } else { cx.doc };
                let mut seen = HashSet::from([id]);
                let paths: Vec<_> = std::iter::once(id).chain(self.with.iter().map(|&(id, ..)| id).filter(|&id| seen.insert(id))).collect();
                let moved = self.at.map(|at| {
                    let editable = path_doc.editable();
                    let anchors: HashSet<_> =
                        std::iter::once((id, si, ai)).chain(self.with.iter().copied().filter(|&(id, ..)| editable(id))).collect();
                    (anchors, at)
                });
                Targets::for_handle_at(cx.snap_art(), path_doc, &paths, moved.as_ref().map(|(anchors, at)| (anchors, *at)))
            });
        }
        let q = self.draw.drag(cx, p, None);
        (q, self.draw.guides().to_vec())
    }
}

/// Snap a picked point (where a transform drag takes hold of the art) to the nearest anchor, centre
/// or corner of an image, placed file, text object or symbol instance, of the selection or of the object under the pointer, when Snap to Point or Smart Guides
/// is on.
pub fn snap_pick(cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
    let (q, guides, _) = snap_near(cx, p, false, false, |t| t);
    (q, guides)
}

/// Snap a transform tool's clicked or hovered reference point as [`snap_pick`] does, also to the
/// visible object under the pointer when it is locked, else to the ruler guides (shown, locked or
/// not) and, with Smart Guides on, to the path segments of the same objects and the middles of the
/// sides of their boxes. An anchor, a corner or a centre in reach wins, then a crossing, then the
/// middle of a segment or side, then a path.
pub(crate) fn snap_reference_point(cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>) {
    let (q, guides, _) = snap_reference_point_onto(cx, p);
    (q, guides)
}

/// [`snap_reference_point`], with the snapped target owner.
pub(crate) fn snap_reference_point_onto(cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>, Option<NodeId>) {
    snap_near(cx, p, true, cx.smart_guides, |t| t.with_rulers(cx))
}

/// Snap `p` to the anchors, box corners and centres (with `segments`, the path segments and the
/// middles of the boxes' sides too) of the selection
/// and of the object under the pointer (with `locked`, the topmost visible one too, which need not
/// be editable), and to what `add` adds to those targets, when Snap to Point or Smart Guides is
/// on. Guide objects count unless the guides are hidden, and art on template layers unless the
/// templates are. Returns the snapped point, its guides, and its owner.
fn snap_near(
    cx: &ToolContext,
    p: Point,
    locked: bool,
    segments: bool,
    add: impl FnOnce(Targets) -> Targets,
) -> (Point, Vec<Overlay>, Option<NodeId>) {
    if !(cx.snap_to_point || cx.smart_guides) {
        return (p, vec![], None);
    }
    let tol = if cx.smart_guides { cx.snap_tol() } else { cx.tol(cx.snap_tolerance) };
    let skip_guides = !cx.guides_visible;
    let mut roots = cx.selection.objects.clone();
    let opt = HitOptions { tol, skip_guides, ..cx.hit_options() };
    roots.extend(hit_test(cx.doc, p, opt).map(|h| h.leaf));
    if locked {
        // For the reference point only, look inside an unfilled path for its center if no
        // painted art was hit. The usual snapping distance still applies.
        let opt = HitOptions { hide_templates: cx.hide_templates, unfilled_interiors: cx.smart_guides, ..opt };
        roots.extend(hit_test_visible(cx.doc, p, opt).map(|h| h.leaf));
    }
    let near = Rect::new(p.x - tol, p.y - tol, p.x + tol, p.y + tol);
    let targets = add(Targets::near(cx.snap_art(), &roots, near, segments, skip_guides, cx.hide_templates)).styled(cx);
    let (q, guides, _, owner) = targets.drawing_hit(p, None, tol, cx.snaps_to_stroke_edges());
    (q, guides, owner)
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
