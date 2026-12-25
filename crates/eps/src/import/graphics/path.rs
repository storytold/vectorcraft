use super::paint::{EXTENT_ARRAYS, polygon, shading_extent};
use super::state::{GState, ccw_turn, turn};
use super::{
    Affine, Appearance, AppearanceItem, BezPath, Dash, FillLayer, FillRule, HAIRLINE, Interp, Key, LIMIT, LineCap, MAX_DASHES, MAX_GSAVE, MAX_NEST,
    MAX_OUTLINED, MAX_OUTLINED_CURVES, MAX_PATH, MEAN_WEIGHTS, Node, NodeId, Obj, Op, OpacityMask, Paint, PathData, PathEl, Point, PsError, Rect,
    Res, Shape, StrokeLayer, Vec2, deep_clips, ps_err,
};
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::miter_limit_in_range;
use vectorcraft_effects::stroke::{MAX_IMPORT_OUTLINE_WIDTH, OUTLINE_TOL, dash, line_outline_untrimmed};

#[cfg(test)]
thread_local! {
    /// How many lines the outlines made on this thread measured to count their dashes.
    static DASHED_LINES_MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`DASHED_LINES_MEASURED`] of this thread.
#[cfg(test)]
pub(crate) fn dashed_lines_measured() -> u64 {
    DASHED_LINES_MEASURED.get()
}

/// `bp` with a moveto wherever it goes on after a `closepath` without one: from the start of the
/// subpath just closed (PLRM 3rd ed., `closepath` in chapter 8).
fn reopened(bp: BezPath) -> BezPath {
    let draws = |el: &PathEl| !matches!(el, PathEl::MoveTo(_) | PathEl::ClosePath);
    if !bp.elements().windows(2).any(|w| matches!(w, [PathEl::ClosePath, next] if draws(next))) {
        return bp;
    }
    let (mut out, mut start, mut closed) = (BezPath::new(), Point::ZERO, false);
    for el in bp.elements() {
        if let PathEl::MoveTo(p) = el {
            start = *p;
        }
        if closed && draws(el) {
            out.move_to(start);
        }
        closed = matches!(el, PathEl::ClosePath);
        out.push(*el);
    }
    out
}

impl Interp<'_> {
    /// User space → document space.
    pub fn xf(&self) -> Affine {
        self.out.page * self.g.ctm
    }

    /// How much user-space lengths grow in the document.
    pub fn scale(&self) -> f64 {
        let s = self.xf().determinant().abs().sqrt();
        if s.is_finite() { s } else { 0.0 }
    }

    /// The current point in user space.
    pub fn user_point(&self) -> Res<Point> {
        let p = self.g.cur.ok_or(PsError::Ps("nocurrentpoint", String::new()))?;
        let inv = self.xf();
        if inv.determinant().abs() < 1e-12 {
            return ps_err("undefinedresult", "");
        }
        Ok(inv.inverse() * p)
    }

    pub fn gsave(&mut self) -> Res {
        if self.saved.len() >= MAX_GSAVE {
            return Err(PsError::Limit("too many saved graphics states"));
        }
        // The copy saved counts what its paint takes for as long as it is there (`GState::live`).
        self.spend_bytes(super::paint_bytes(&self.g.paint))?;
        self.alloc(std::mem::size_of_val(self.g.path.elements()))?;
        self.saved.push(GState { save: None, ..self.g.clone() });
        Ok(())
    }

    pub fn grestore(&mut self) {
        if let Some(g) = self.saved.pop() {
            self.g = g;
        }
    }

    /// `grestore`: back to the graphics state last saved, which stays saved when an open `save`
    /// saved it: only `restore` takes that one away (PLRM 3rd ed., `grestore` in chapter 8).
    pub(super) fn grestore_to_save(&mut self) -> Res {
        match self.saved.last() {
            Some(g) if self.saved_by_open_save(g) => self.back_to(self.saved.len() - 1),
            _ => {
                self.grestore();
                Ok(())
            }
        }
    }

    /// `grestoreall`: back to the graphics state the innermost open `save` saved, which stays saved,
    /// or without one to the first one saved.
    pub(super) fn grestore_all(&mut self) -> Res {
        if let Some(i) = self.saved.iter().rposition(|g| self.saved_by_open_save(g)) {
            return self.back_to(i);
        }
        self.saved.truncate(1);
        self.grestore();
        Ok(())
    }

    /// Back to the `i`th graphics state saved, which stays saved.
    fn back_to(&mut self, i: usize) -> Res {
        self.saved.truncate(i + 1);
        let Some(g) = self.saved.last().cloned() else { return Ok(()) };
        self.spend_elements(g.path.elements().len())?;
        self.g = g;
        Ok(())
    }

    /// End the `gsave` an operator made for a procedure it ran, with what the procedure left saved
    /// (`depth`: how many graphics states were saved after it). A procedure that restored too many
    /// has ended it already.
    pub(in super::super) fn end_gsave(&mut self, depth: usize) {
        self.saved.truncate(depth);
        if self.saved.len() == depth {
            self.grestore();
        }
    }

    // ---------- paths ----------

    /// Room for one more element in the current path.
    pub fn grow(&self) -> Res {
        if self.g.path.elements().len() >= MAX_PATH {
            return Err(PsError::Limit("a path has too many points"));
        }
        Ok(())
    }

    /// Count `n` path elements an operator makes, reads or copies against the operation budget,
    /// an operation each: making or reading an element takes up to about as long as an operation,
    /// and copying one takes less (measured).
    pub(super) fn spend_elements(&mut self, n: usize) -> Res {
        self.spend(n as u64)
    }

    pub(super) fn move_to(&mut self, p: Point) -> Res {
        self.grow()?;
        // Consecutive movetos: the last one counts.
        if let Some(PathEl::MoveTo(_)) = self.g.path.elements().last() {
            self.g.path.pop();
        }
        self.g.path.move_to(p);
        self.g.cur = Some(p);
        self.g.start = Some(p);
        Ok(())
    }

    pub(super) fn line_to(&mut self, p: Point) -> Res {
        self.grow()?;
        if self.g.cur.is_none() {
            return ps_err("nocurrentpoint", "");
        }
        self.g.path.line_to(p);
        self.g.cur = Some(p);
        Ok(())
    }

    /// Path elements in user space appended (the first move a line when there is a current point),
    /// each counted against the operation budget.
    fn append_user(&mut self, els: impl Iterator<Item = PathEl>) -> Res {
        let xf = self.xf();
        for el in els {
            self.spend_elements(1)?;
            match el {
                PathEl::MoveTo(p) => {
                    let p = xf * p;
                    if self.g.cur.is_some() { self.line_to(p)? } else { self.move_to(p)? }
                }
                PathEl::LineTo(p) => self.line_to(xf * p)?,
                PathEl::QuadTo(a, p) => {
                    self.grow()?;
                    self.g.path.quad_to(xf * a, xf * p);
                    self.g.cur = Some(xf * p);
                }
                PathEl::CurveTo(a, b, p) => {
                    self.grow()?;
                    self.g.path.curve_to(xf * a, xf * b, xf * p);
                    self.g.cur = Some(xf * p);
                }
                PathEl::ClosePath => {
                    self.grow()?;
                    self.g.path.close_path();
                }
            }
        }
        Ok(())
    }

    /// `arc` / `arcn`: from angle `a1` to `a2` (degrees, counter-clockwise or clockwise).
    pub(super) fn arc(&mut self, c: Point, r: f64, a1: f64, a2: f64, ccw: bool) -> Res {
        // `arc` raises `a2` by multiples of 360 until it is at least `a1`, and `arcn` lowers it
        // until it is at most `a1` (PLRM 3rd ed., `arc` and `arcn` in chapter 8). Those sweeps,
        // and the first endpoint, are worked out from what is left of each angle after whole turns.
        let sweep = if ccw && a2 < a1 {
            ccw_turn(a1, a2)
        } else if !ccw && a2 > a1 {
            -ccw_turn(a2, a1)
        } else {
            a2 - a1
        };
        let tau = std::f64::consts::TAU;
        let sweep = sweep.to_radians().clamp(-tau * 4.0, tau * 4.0);
        let a1 = (a1 % 360.0).to_radians();
        let start = c + Vec2::new(r * a1.cos(), r * a1.sin());
        self.append_user(std::iter::once(PathEl::MoveTo(start)))?;
        let arc = kurbo::Arc::new(c, Vec2::new(r, r), a1, sweep, 0.0);
        let tol = (0.01 / self.scale().max(1e-9)).max(1e-9);
        self.append_user(arc.append_iter(tol))
    }

    /// `arct` / `arcto`: a line towards `p1` rounded with radius `r` into the line to `p2`; the
    /// tangent points (user space).
    pub(super) fn arct(&mut self, p1: Point, p2: Point, r: f64) -> Res<[Point; 2]> {
        let p0 = self.user_point()?;
        let (u, v) = (p0 - p1, p2 - p1);
        let (lu, lv) = (u.hypot(), v.hypot());
        let cross = u.cross(v);
        if lu < 1e-12 || lv < 1e-12 || cross.abs() < 1e-12 || r <= 0.0 {
            self.append_user(std::iter::once(PathEl::LineTo(p1)))?;
            return Ok([p1, p1]);
        }
        let (u, v) = (u / lu, v / lv);
        let half = u.dot(v).clamp(-1.0, 1.0).acos() / 2.0;
        let dist = r / half.tan();
        let (t1, t2) = (p1 + u * dist, p1 + v * dist);
        let bis = (u + v).normalize();
        let c = p1 + bis * (r / half.sin());
        let (a1, a2) = ((t1 - c).atan2(), (t2 - c).atan2());
        self.append_user(std::iter::once(PathEl::LineTo(t1)))?;
        let tol = (0.01 / self.scale().max(1e-9)).max(1e-9);
        let arc = kurbo::Arc::new(c, Vec2::new(r, r), a1, turn(a1, a2), 0.0);
        self.append_user(arc.append_iter(tol))?;
        Ok([t1, t2])
    }

    fn rect_path(&self, x: f64, y: f64, w: f64, h: f64) -> BezPath {
        let xf = self.xf();
        let mut bp = BezPath::new();
        bp.move_to(xf * Point::new(x, y));
        bp.line_to(xf * Point::new(x + w, y));
        bp.line_to(xf * Point::new(x + w, y + h));
        bp.line_to(xf * Point::new(x, y + h));
        bp.close_path();
        bp
    }

    /// The rectangles of `rectfill`, `rectstroke` and `rectclip`: `x y w h` or an array of them.
    pub(super) fn rects(&mut self) -> Res<BezPath> {
        let nums: Vec<f64> = match self.stack.last() {
            Some(Obj::Array { .. }) => {
                let items = self.pop_array()?;
                // Five elements a rectangle, counted before the array is read.
                self.spend_elements(items.len() / 4 * 5)?;
                let v: Option<Vec<f64>> = items.borrow().iter().map(Obj::as_num).collect();
                v.ok_or(PsError::Ps("typecheck", String::new()))?
            }
            _ => self.nums::<4>()?.to_vec(),
        };
        if nums.len() / 4 * 5 >= MAX_PATH {
            return Err(PsError::Limit("a path has too many points"));
        }
        let mut bp = BezPath::new();
        for [x, y, w, h] in nums.as_chunks::<4>().0 {
            bp.extend(self.rect_path(*x, *y, *w, *h));
        }
        Ok(bp)
    }

    // ---------- painting ----------

    pub(in super::super) fn fill_path(&mut self, bp: BezPath, rule: FillRule) -> Res {
        if bp.elements().is_empty() || self.g.null {
            return Ok(());
        }
        // A mesh pattern paints its shading inside the path.
        if let Some((sh, m)) = self.g.mesh.clone() {
            let clips = self.g.clips.clone();
            self.clip_with(bp, rule);
            let r = self.mesh_fill(&sh, m);
            self.g.clips = clips;
            return r;
        }
        if self.g.paint.is_none() {
            return Ok(());
        }
        // Each object drawn has a copy of its paint: a gradient's stops can take far more than its path.
        let bytes = super::paint_bytes(&self.g.paint);
        self.spend_bytes(bytes)?;
        self.keep(bytes)?;
        let (paint, overprint) = (self.g.paint.clone(), self.g.overprint);
        if !self.out.fill(bp, rule, paint, overprint, &self.g.clips) {
            // The object left out took its copy with it.
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// Fill `area` with `paint`, a pattern paint (the mesh of a mesh pattern in its place), seen
    /// through `mask`: an image mask painted with a pattern.
    pub(in super::super) fn fill_area(&mut self, paint: Paint, area: BezPath, mask: Option<OpacityMask>) -> Res {
        let clips = self.g.clips.clone();
        if let Some((sh, m)) = self.g.mesh.clone() {
            let Some(node) = self.mesh_art(&sh, m)? else { return Ok(()) };
            // The opacity mask hides what lies past the image.
            if mask.is_none() {
                self.clip_with(area, FillRule::NonZero);
            }
            let inside = std::mem::replace(&mut self.g.clips, clips);
            self.out.push(node.with_mask(mask.map(Box::new)), &inside);
            return Ok(());
        }
        // Not extended, a gradient paints only between its ends, which each mask reads again.
        if let Some((sh, _)) = self.g.shading.clone() {
            self.spend_numbers(&sh, &EXTENT_ARRAYS)?;
        }
        let extent = self.g.shading.as_ref().and_then(|(sh, m)| shading_extent(sh, *m, area.bounding_box()));
        if extent.as_ref().is_some_and(|pts| pts.len() < 3) {
            return Ok(());
        }
        let bytes = super::paint_bytes(&paint);
        self.keep(bytes)?;
        if let Some(pts) = extent {
            self.clip_with(polygon(&pts), FillRule::NonZero);
        }
        let item = AppearanceItem::Fill(FillLayer { overprint: self.g.overprint, ..FillLayer::new(paint) });
        let node = Node::path(NodeId(0), PathData::from_bezpath(&area), Appearance { items: vec![item], ..Appearance::default() });
        let inside = std::mem::replace(&mut self.g.clips, clips);
        if self.out.push(node.with_mask(mask.map(Box::new)), &inside).is_none() {
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// Stroke `bp` (document space) with the graphics state's line. The transform applies to the
    /// line as well as to the path (PLRM 3rd ed., `stroke` and `setlinewidth` in chapter 8), so one
    /// that stretches makes a line wider in one direction than in another: it is drawn as its
    /// outline, filled, unless a stroke of one weight draws the same.
    pub(super) fn stroke_path(&mut self, bp: BezPath) -> Res {
        if bp.elements().is_empty() || self.g.paint.is_none() || self.g.null {
            return Ok(());
        }
        let (weight, dashes) = match self.one_weight(&bp) {
            Some(scales) => scales,
            None => {
                if self.out.outlined < MAX_OUTLINED
                    && let Some(outline) = self.outline_within_limits(&bp)?
                {
                    let points = outline.elements().len();
                    self.out.outlined = self.out.outlined.saturating_add(points);
                    if points == 0 {
                        // The line paints nothing: it lies in a gap of its dashes, or has no length.
                        return Ok(());
                    }
                    if points < MAX_PATH {
                        let mut mean = self.stroke_layer(self.scale(), self.scale())?;
                        mean.keep_in_range();
                        // The outline and the stroke kept with it each have a copy of the paint.
                        let bytes = super::paint_bytes(&mean.paint);
                        self.spend_bytes(bytes)?;
                        self.keep(bytes.saturating_mul(2))?;
                        if !self.out.line_outline(bp, mean, outline, &self.g.clips) {
                            self.unalloc(bytes.saturating_mul(2));
                        }
                        return Ok(());
                    }
                }
                self.out.warn(MEAN_WEIGHTS);
                (self.scale(), self.scale())
            }
        };
        let mut st = self.stroke_layer(weight, dashes)?;
        st.keep_in_range();
        let bytes = super::paint_bytes(&st.paint);
        self.keep(bytes)?;
        if !self.out.stroke(bp, st, &self.g.clips) {
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// The space a line is worked out in and what maps it into the document: user space, enlarged
    /// as much as the transform stretches it the most. `None` when the transform stretches alike in
    /// every direction, flattens what it draws or isn't finite.
    fn stretched(&self) -> Option<(f64, Affine)> {
        let (xf, mean) = (self.xf(), self.scale());
        let most = max_stretch(xf);
        let least = mean * mean / most;
        let uneven = most.is_finite() && least > 1e-9 * most && most - least > 1e-6 * most;
        uneven.then(|| (most, xf * Affine::scale(most.recip())))
    }

    /// How many times larger the weight and the dashes of a stroke are than the graphics state's
    /// line, for the stroke along `bp` (document space) that draws what the line does. `None` when
    /// no stroke of one weight does.
    fn one_weight(&mut self, bp: &BezPath) -> Option<(f64, f64)> {
        let mean = self.scale();
        let Some((most, _)) = self.stretched() else { return Some((mean, mean)) };
        self.out.sized = true;
        let shown = self.g.width * self.out.enlarged;
        // Only a butt cap ends with the line, whatever its weight; a hairline's cap doesn't show.
        if (shown * most <= HAIRLINE || self.g.cap == LineCap::Butt)
            && let Some(scales) = self.straight_scales(bp, most)
        {
            return Some(scales);
        }
        // A line thinner than a hairline in some direction stays a stroke, which the canvas shows
        // however far it is zoomed out: the thin parts of an outline would fade away. (A line of
        // zero width is a hairline whatever the transform.)
        let least = mean * mean / most;
        let thin = shown * least < HAIRLINE;
        // Close enough: neither edge of the line is further off than an outline may be, and dashes
        // are as good as their length.
        let spread = most - least;
        let close = shown * spread / 2.0 <= OUTLINE_TOL && (self.g.dash.is_empty() || spread <= 1e-3 * most);
        (thin || close).then_some((mean, mean))
    }

    /// [`Self::one_weight`] for straight lines along a direction that the transform, which
    /// stretches `most` at most, keeps square to the one across it: each is as wide as the
    /// transform stretches what is across it, and its dashes as long as it stretches what is along
    /// it. A line may be made of several segments that go on in one direction. `None` for any other
    /// path, or lines whose weights differ.
    fn straight_scales(&self, bp: &BezPath, most: f64) -> Option<(f64, f64)> {
        let [a, b, c, d, ..] = self.xf().as_coeffs();
        let xf = Affine::new([a, b, c, d, 0.0, 0.0]);
        let inv = xf.inverse();
        let (mut scales, mut from): (Option<(f64, f64)>, Option<Point>) = (None, None);
        // The direction of the segment before, in the same subpath.
        let mut before: Option<Vec2> = None;
        for el in bp.elements() {
            match *el {
                PathEl::MoveTo(p) => (from, before) = (Some(p), None),
                PathEl::LineTo(p) => {
                    let along = p - from.replace(p)?;
                    if along == Vec2::ZERO {
                        continue;
                    }
                    // A line that turns back has a join at its tip, which can reach past it.
                    if before.replace(along).is_some_and(|b| b.dot(along) <= 0.0) {
                        return None;
                    }
                    let user = (inv * along.to_point()).to_vec2();
                    let across = (xf * Point::new(-user.y, user.x)).to_vec2();
                    let (weight, dashes) = (across.hypot() / user.hypot(), along.hypot() / user.hypot());
                    let same = scales.is_none_or(|(w, _)| (w - weight).abs() <= 1e-6 * most);
                    // Written so that a NaN is not accepted.
                    if !(along.dot(across).abs() <= 1e-6 * along.hypot() * across.hypot() && same) {
                        return None;
                    }
                    scales.get_or_insert((weight, dashes));
                }
                _ => return None,
            }
        }
        scales
    }

    /// The outline of the graphics state's line along `bp` (document space), to be filled by the
    /// non-zero rule. The path, the dashes and the outline count against the operation budget. A
    /// line with too many dashes to cut, or with curves too far away to measure, is outlined
    /// without them.
    pub(super) fn stroke_outline(&mut self, bp: &BezPath) -> Res<BezPath> {
        Ok(self.outline_of_line(bp, false)?.unwrap_or_default())
    }

    /// [`Self::stroke_outline`], or `None` for a line whose dashes are too many to cut, or whose
    /// curves are too many or too far away for an outline of bounded size.
    fn outline_within_limits(&mut self, bp: &BezPath) -> Res<Option<BezPath>> {
        self.outline_of_line(bp, true)
    }

    fn outline_of_line(&mut self, bp: &BezPath, within_limits: bool) -> Res<Option<BezPath>> {
        self.out.sized = true;
        // A line of zero width is as thin as the device draws whatever the transform.
        let (k, placed) = self.stretched().filter(|_| self.g.width > 0.0).unwrap_or((self.scale(), Affine::IDENTITY));
        // As fine as the size it is shown at asks for.
        let (k, placed) = (k * self.out.enlarged, placed * Affine::scale(self.out.enlarged.recip()));
        let line = reopened(if placed == Affine::IDENTITY { bp.clone() } else { placed.inverse() * bp });
        let mut st = self.stroke_layer(k, k)?;
        let near = |p: Point| p.x.abs() <= LIMIT && p.y.abs() <= LIMIT;
        // The work of measuring a curve grows with its size: one too far away, or with a point
        // that is no number, is not measured. The lines of `strokepath` keep their dashes further
        // out, as they are only a clip or a path to paint.
        let far = if within_limits { LIMIT } else { LIMIT * LIMIT };
        let (mut curves, mut measurable) = (0usize, true);
        for seg in bp.segments().filter(|seg| !matches!(seg, kurbo::PathSeg::Line(_))) {
            let c = seg.to_cubic();
            curves += 1;
            measurable &= [c.p0, c.p1, c.p2, c.p3].into_iter().all(|p| p.x.abs() <= far && p.y.abs() <= far);
        }
        if within_limits && curves > 0 {
            let b = bp.control_box();
            if !(measurable && curves <= MAX_OUTLINED_CURVES && near(b.origin()) && near(Point::new(b.x1, b.y1))) {
                return Ok(None);
            }
        }
        // The path, the dashes and the outline count as elements, the path before it is measured.
        self.spend_elements(line.elements().len())?;
        // A dash pattern far finer than the path would make countless pieces.
        let period: f64 = st.dash.as_ref().map_or(0.0, |d| d.pattern.iter().sum());
        let periods = if st.dash.is_none() || period <= 0.0 {
            0.0
        } else if measurable {
            #[cfg(test)]
            DASHED_LINES_MEASURED.set(DASHED_LINES_MEASURED.get().saturating_add(1));
            line.perimeter(1e-3) / period
        } else {
            f64::INFINITY
        };
        // Each entry of the dash pattern in each period.
        let dashes = st.dash.as_ref().map_or(0.0, |d| periods * d.pattern.len() as f64) as usize;
        if within_limits
            && ((curves > 0 && curves.saturating_add(dashes) > MAX_OUTLINED_CURVES) || st.dash.as_ref().is_some_and(|d| dash(&line, d).is_none()))
        {
            return Ok(None);
        }
        if st.dash.is_some() && !(period > 0.0 && periods < MAX_DASHES) {
            st.dash = None;
        }
        // The file's own stroke geometry: Trim Inner Stroke Lobes on Tight Curves does not apply.
        let mut outline = line_outline_untrimmed(&line, &st, st.width.min(MAX_IMPORT_OUTLINE_WIDTH), OUTLINE_TOL);
        let dashes = if st.dash.is_some() { dashes } else { 0 };
        self.spend_elements(dashes.saturating_add(outline.elements().len()))?;
        if placed != Affine::IDENTITY {
            outline.apply_affine(placed);
        }
        Ok(Some(outline))
    }

    /// The graphics state's line as a stroke whose weight is `weight` times and whose dashes are
    /// `dashes` times as large. Each entry of the dash pattern it copies counts as an operation, and
    /// its paint by the bytes copied. The weight and dashes are the program's, also past the ranges a
    /// document takes: `strokepath` makes an outline of them, and [`Self::stroke_path`] keeps those
    /// of the strokes it draws in range.
    fn stroke_layer(&mut self, weight: f64, dashes: f64) -> Res<StrokeLayer> {
        self.spend(self.g.dash.len() as u64)?;
        self.spend_bytes(super::paint_bytes(&self.g.paint))?;
        let w = self.g.width * weight;
        let mut st = StrokeLayer::new(self.g.paint.clone(), if w > 0.0 && w.is_finite() { w } else { HAIRLINE });
        st.cap = self.g.cap;
        st.join = self.g.join;
        st.miter_limit = miter_limit_in_range(self.g.miter);
        st.overprint = self.g.overprint;
        let pattern: Vec<f64> = self.g.dash.iter().map(|d| d * dashes).collect();
        let dash = Dash { pattern, offset: self.g.dash_offset * dashes, align_corners: false };
        st.dash = dash.is_dashed().then_some(dash);
        Ok(st)
    }

    /// The current path in user space, each element as its operator and points (quadratic
    /// segments as cubic ones).
    fn user_elements(&self) -> Res<Vec<(Op, Vec<Point>)>> {
        let xf = self.xf();
        if xf.determinant().abs() < 1e-12 {
            return ps_err("undefinedresult", "");
        }
        let inv = xf.inverse();
        let mut last = Point::ZERO;
        let mut out = Vec::with_capacity(self.g.path.elements().len());
        for el in self.g.path.elements() {
            let (op, pts) = match *el {
                PathEl::MoveTo(p) => (Op::MoveTo, vec![p]),
                PathEl::LineTo(p) => (Op::LineTo, vec![p]),
                PathEl::QuadTo(a, p) => (Op::CurveTo, vec![last + (a - last) * (2.0 / 3.0), p + (a - p) * (2.0 / 3.0), p]),
                PathEl::CurveTo(a, b, p) => (Op::CurveTo, vec![a, b, p]),
                PathEl::ClosePath => (Op::ClosePath, vec![]),
            };
            last = pts.last().copied().unwrap_or(last);
            out.push((op, pts.into_iter().map(|p| inv * p).collect()));
        }
        Ok(out)
    }

    /// `pathforall`: the current path in user space, each element through its procedure.
    pub(super) fn path_for_all(&mut self) -> Res {
        let close = self.pop_proc()?;
        let curve = self.pop_proc()?;
        let line = self.pop_proc()?;
        let mv = self.pop_proc()?;
        self.spend_elements(self.g.path.elements().len())?;
        for (op, pts) in self.user_elements()? {
            for p in pts {
                self.push_num(p.x)?;
                self.push_num(p.y)?;
            }
            let proc = match op {
                Op::MoveTo => &mv,
                Op::LineTo => &line,
                Op::CurveTo => &curve,
                _ => &close,
            };
            if !self.body(proc)? {
                break;
            }
        }
        Ok(())
    }

    /// Append user path `up` to the current path: a procedure of path operators, or the encoded
    /// form (numbers and a string of operator codes).
    pub(super) fn user_path(&mut self, up: Obj) -> Res {
        let items = up.items().cloned().ok_or(PsError::Ps("typecheck", "a user path".into()))?;
        let encoded = match (items.get(0), items.get(1), items.len()) {
            (Some(nums @ (Obj::Array { .. } | Obj::Str(_))), Some(Obj::Str(ops)), 2) => Some((nums, ops)),
            _ => None,
        };
        let Some((nums, ops)) = encoded else { return self.call(Obj::Array { items, exec: true }) };
        // The operators by code, with how many operands each takes.
        const OPS: [(Op, usize); 12] = [
            (Op::SetBBox, 4),
            (Op::MoveTo, 2),
            (Op::RMoveTo, 2),
            (Op::LineTo, 2),
            (Op::RLineTo, 2),
            (Op::CurveTo, 6),
            (Op::RCurveTo, 6),
            (Op::Arc, 5),
            (Op::Arcn, 5),
            (Op::Arct, 5),
            (Op::ClosePath, 0),
            (Op::UCache, 0),
        ];
        let nums: Vec<f64> = match nums {
            Obj::Array { items, .. } => {
                // Each entry of the data array and each byte of the operator string counts as an
                // element read.
                self.spend_elements(items.len().saturating_add(ops.len()))?;
                items.borrow().iter().filter_map(Obj::as_num).collect()
            }
            _ => return ps_err("typecheck", "an encoded user path"),
        };
        let mut next = nums.into_iter();
        let mut repeat = 1usize;
        for code in ops.to_vec() {
            if code >= 32 {
                repeat = usize::from(code - 32);
                continue;
            }
            let &(op, n) = OPS.get(usize::from(code)).ok_or(PsError::Ps("rangecheck", "a user path".into()))?;
            for _ in 0..std::mem::replace(&mut repeat, 1) {
                for _ in 0..n {
                    let v = next.next().ok_or(PsError::Ps("rangecheck", "a user path".into()))?;
                    self.push_num(v)?;
                }
                // Each operator run counts as an operation.
                self.spend(1)?;
                self.op(op)?;
            }
        }
        Ok(())
    }

    /// `ufill`, `ueofill`, `ustroke` (with an optional matrix): paint a user path, keeping the
    /// current path.
    pub(super) fn paint_user_path(&mut self, op: Op) -> Res {
        let m = match (op, self.stack.last()) {
            (Op::UStroke, Some(Obj::Array { items, exec: false })) if items.len() == 6 && self.stack.len() >= 2 => Some(self.pop_matrix()?),
            _ => None,
        };
        let up = self.pop()?;
        self.gsave()?;
        let depth = self.saved.len();
        self.take_path();
        let r = self.user_path(up).and_then(|()| {
            if let Some(m) = m {
                self.g.ctm *= m;
            }
            let bp = self.take_path();
            match op {
                Op::UStroke => self.stroke_path(bp),
                _ => self.fill_path(bp, if op == Op::UEoFill { FillRule::EvenOdd } else { FillRule::NonZero }),
            }
        });
        self.end_gsave(depth);
        r
    }

    /// `upath`: the current path as a user path (a procedure, in user space).
    pub(super) fn upath(&mut self) -> Res {
        self.pop_bool()?;
        let elements = self.user_elements()?;
        let b = self.xf().inverse().transform_rect_bbox(self.g.path.bounding_box());
        let mut items: Vec<Obj> = [b.x0, b.y0, b.x1, b.y1].into_iter().map(Obj::Real).collect();
        items.push(Obj::Op(Op::SetBBox));
        for (op, pts) in elements {
            items.extend(pts.iter().flat_map(|p| [Obj::Real(p.x), Obj::Real(p.y)]));
            items.push(Obj::Op(op));
        }
        self.alloc(items.len() * std::mem::size_of::<Obj>())?;
        self.push(Obj::proc(items))
    }

    /// `execform`: the form's `PaintProc` run with its matrix, clipped to its box.
    pub(super) fn exec_form(&mut self) -> Res {
        let d = self.pop_dict()?;
        self.spend_numbers(&d, &["BBox"])?;
        let get = |k: &str| d.borrow().get(&Key::name(k)).cloned();
        let m = get("Matrix").and_then(|o| o.items().and_then(|i| crate::import::interp::matrix_of(&i.borrow()))).unwrap_or(Affine::IDENTITY);
        let bbox: Vec<f64> = get("BBox").and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(Obj::as_num).collect())).unwrap_or_default();
        let paint = get("PaintProc").ok_or(PsError::Ps("undefined", "PaintProc".into()))?;
        self.gsave()?;
        let depth = self.saved.len();
        self.g.ctm *= m;
        if let [x0, y0, x1, y1] = bbox[..] {
            let bp = self.rect_path(x0, y0, x1 - x0, y1 - y0);
            self.take_path();
            self.clip_with(bp, FillRule::NonZero);
        }
        self.push(Obj::Dict(d))?;
        let r = self.call(paint);
        self.end_gsave(depth);
        r
    }

    pub(in super::super) fn take_path(&mut self) -> BezPath {
        self.g.cur = None;
        self.g.start = None;
        std::mem::take(&mut self.g.path)
    }

    pub(super) fn clip_with(&mut self, path: BezPath, rule: FillRule) {
        if self.out.repeats_clip(&path, rule, self.saved.len(), &self.g.clips) {
            return;
        }
        if let Some(c) = self.out.clip(path, rule) {
            if self.g.clips.len() < MAX_NEST {
                self.g.clips.push(c);
            } else {
                self.out.warn(&deep_clips());
            }
        }
        self.out.clipped(&self.g.clips);
    }

    /// The area the clip leaves, in document space (the page without a clip). The clip path read
    /// counts against the operation budget.
    pub(super) fn clip_bounds(&mut self) -> Res<Rect> {
        let (bounds, len) =
            self.g.clips.iter().rev().find_map(|c| c.region.as_ref()).map_or((self.out.frame, 0), |(p, _)| (p.bounding_box(), p.elements().len()));
        self.spend_elements(len)?;
        Ok(bounds)
    }
}
