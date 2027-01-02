use super::paint::{Ends, Part, ends_key, shading_area};
use super::state::{GState, LostClips, ccw_turn, turn};
use super::transfer::Shown;
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, Clip, ColorCounts, Dash, FillLayer, FillRule, HAIRLINE, Interp, Key, LineJoin, MAX_GSAVE,
    MAX_NEST, MAX_PATH, Node, NodeId, Obj, Op, OpacityMask, Paint, PathData, PathEl, Point, PsError, Rect, Res, Shape, StrokeLayer, Unsure, Vec2,
    deep_clips, ps_err,
};
use vectorcraft_doc::miter_limit_in_range;
use vectorcraft_doc::stroke_geometry::stretched::{FileLine, MEAN_WEIGHTS};

/// Work a point of the area a shading paints costs against the operation budget, to find it or to
/// keep a clip of it.
const POINT_OPS: u64 = 16;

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
        let Some((paint, elements)) = self.saved.last().map(|g| (super::paint_bytes(&g.paint), g.path.elements().len())) else { return Ok(()) };
        // What the copy takes is paid for first, as `gsave` pays for its own.
        self.spend_bytes(paint)?;
        self.spend_elements(elements)?;
        if let Some(g) = self.saved.last() {
            self.g = g.clone();
        }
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
        let bp = without_last_point(bp);
        if self.g.null || bp.elements().is_empty() {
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
        // A fill without an area, such as that of a straight line, shows nothing.
        let empty = self.awaits_first_art() && !self.covers_area(&bp, rule)?;
        let shown = if empty { Shown::Within(Rect::ZERO) } else { Shown::Fill(&bp, rule) };
        let Some(clips) = self.painted_clips_through(bp.bounding_box(), shown)? else { return Ok(()) };
        // Each object drawn has a copy of its paint: a gradient's stops can take far more than its path.
        let bytes = super::paint_bytes(&self.g.paint);
        self.spend_bytes(bytes)?;
        self.keep(bytes)?;
        let (paint, overprint) = (self.g.paint.clone(), self.g.overprint);
        if !self.out.fill(bp, rule, paint, overprint, &clips) {
            // The object left out took its copy with it.
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// The clips for art within `area` painted in the current color: those in force and, when that
    /// is a gradient that stops at an end inside `area`, one more around what it paints. `None` when
    /// it paints none of `area`. Art painted with it in a row shares the clip.
    pub(in super::super) fn painted_clips(&mut self, area: Rect) -> Res<Option<Vec<Arc<Clip>>>> {
        self.painted_clips_through(area, Shown::Within(area))
    }

    /// [`Self::painted_clips`] for art that paints only where it is `shown`.
    fn painted_clips_through(&mut self, area: Rect, shown: Shown<'_>) -> Res<Option<Vec<Arc<Clip>>>> {
        let mut clips = self.g.clips.clone();
        let Some((sh, m)) = self.g.shading.clone().filter(|_| area.is_finite()) else {
            self.note_art(shown)?;
            return Ok(Some(clips));
        };
        let key = ends_key(&sh);
        let mut ends = match self.out.ends.take() {
            Some(e) if e.key == key && e.m == m && e.within.contains_rect(area) => e,
            _ => {
                // Past the page, for the stroke of a path filled with it to share the clip.
                let page = self.out.frame;
                let past = page.width().max(page.height()).max(2.0) / 2.0;
                let within = area.union(page).inflate(past, past);
                let paints = shading_area(&sh, m, within);
                // Each side of it was cut from all the sides before.
                self.spend(paints.as_ref().map_or(0, |p| POINT_OPS * p.work()))?;
                Ends { key, m, within, paints, clip: None }
            }
        };
        // Each of its points is looked at for each object.
        self.spend(ends.paints.as_ref().map_or(0, |p| p.work()))?;
        let part = ends.paints.as_ref().map_or(Part::Whole, |p| p.part_of(area));
        if let (Part::Some, Some(painted)) = (part, &ends.paints) {
            // A clip made or a group begun since the shared clip was made goes around the art before it.
            let around = [clips.last(), self.out.groups.last()].map(|c| c.map_or(0, |c| c.id));
            if ends.clip.as_ref().is_none_or(|(_, made)| *made != around) {
                self.spend(POINT_OPS * painted.work())?;
                ends.clip = Some((self.out.new_clip(painted.path.clone(), painted.rule), around));
            }
            if clips.len() >= MAX_NEST {
                self.out.warn(&deep_clips());
            } else if let Some((clip, _)) = &ends.clip {
                clips.push(clip.clone());
            }
        }
        let paints = part != Part::Nothing;
        if paints {
            self.note_gradient(shown, ends.paints.as_ref())?;
        }
        self.out.ends = Some(ends);
        Ok(paints.then_some(clips))
    }

    /// Fill `area` with `paint`, a pattern paint (the mesh of a mesh pattern in its place), seen
    /// through `mask`: an image mask painted with a pattern, and the part of `area` that holds what shows through it.
    pub(in super::super) fn fill_area(&mut self, paint: Paint, area: BezPath, mask: Option<(OpacityMask, BezPath)>) -> Res {
        let (mask, seen) = mask.unzip();
        let shown = Shown::Fill(seen.as_ref().unwrap_or(&area), FillRule::NonZero);
        if let Some((sh, m)) = self.g.mesh.clone() {
            let Some((node, mode)) = self.mesh_art(&sh, m, Some(shown))? else { return Ok(()) };
            let clips = self.g.clips.clone();
            // The opacity mask hides what lies past the image.
            if mask.is_none() {
                self.clip_with(area, FillRule::NonZero);
            }
            let inside = std::mem::replace(&mut self.g.clips, clips);
            self.out.push_colored(node.with_mask(mask.map(Box::new)), &inside, ColorCounts::of_mesh(mode));
            return Ok(());
        }
        let Some(inside) = self.painted_clips_through(area.bounding_box(), shown)? else { return Ok(()) };
        let bytes = super::paint_bytes(&paint);
        self.keep(bytes)?;
        let colors = ColorCounts::of_paint(&paint);
        let item = AppearanceItem::Fill(FillLayer { overprint: self.g.overprint, ..FillLayer::new(paint) });
        let node = Node::path(NodeId(0), PathData::from_bezpath(&area), Appearance { items: vec![item], ..Appearance::default() });
        if self.out.push_colored(node.with_mask(mask.map(Box::new)), &inside, colors).is_none() {
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// Stroke `bp` (document space) with the graphics state's line. The transform applies to the
    /// line as well as to the path (PLRM 3rd ed., `stroke` and `setlinewidth` in chapter 8), so one
    /// that stretches makes a line wider in one direction than in another: it is drawn as its
    /// outline, filled, unless a stroke of one weight draws the same.
    pub(super) fn stroke_path(&mut self, bp: BezPath) -> Res {
        let bp = without_last_point(bp);
        if bp.elements().is_empty() || self.g.paint.is_none() || self.g.null {
            return Ok(());
        }
        let line = self.line();
        self.out.sized |= line.stretch().is_some();
        let (weight, dashes) = match line.one_weight(&bp) {
            Some(scales) => scales,
            None => {
                if let Some(outline) = self.outline_for_stroke(&bp)? {
                    if outline.elements().is_empty() {
                        // The line paints nothing: it lies in a gap of its dashes, or has no length.
                        return Ok(());
                    }
                    let shown = Shown::Fill(&outline, FillRule::NonZero);
                    let Some(clips) = self.painted_clips_through(outline.bounding_box(), shown)? else { return Ok(()) };
                    let mut mean = self.stroke_layer(self.scale(), self.scale())?;
                    mean.keep_in_range();
                    // The outline and the stroke kept with it each have a copy of the paint.
                    let bytes = super::paint_bytes(&mean.paint);
                    self.spend_bytes(bytes)?;
                    self.keep(bytes.saturating_mul(2))?;
                    if !self.out.line_outline(bp, mean, outline, &clips) {
                        self.unalloc(bytes.saturating_mul(2));
                    }
                    return Ok(());
                }
                (self.scale(), self.scale())
            }
        };
        let mut st = self.stroke_layer(weight, dashes)?;
        st.keep_in_range();
        // As far as a miter join or the corner of a square cap reaches.
        let reach = st.width / 2.0 * if st.join == LineJoin::Miter { st.miter_limit.max(2.0) } else { 2.0 };
        let area = bp.bounding_box().inflate(reach, reach);
        // A line can lie in a gap of its dashes, and butt caps leave nothing of one without length.
        let painted = if self.awaits_first_art() { self.painted_line(&bp)? } else { None };
        let shown = painted.as_ref().map_or(Shown::Within(area), |outline| Shown::Fill(outline, FillRule::NonZero));
        let Some(clips) = self.painted_clips_through(area, shown)? else { return Ok(()) };
        let bytes = super::paint_bytes(&st.paint);
        self.keep(bytes)?;
        if !self.out.stroke(bp, st, &clips) {
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// The graphics state's line.
    fn line(&self) -> FileLine {
        FileLine { xf: self.xf(), width: self.g.width, cap: self.g.cap, dashed: !self.g.dash.is_empty(), enlarged: self.out.enlarged }
    }

    /// The outline of the graphics state's line along `bp` (document space), to be filled by the
    /// non-zero rule. The path, the dashes and the outline count against the operation budget. A
    /// line with too many dashes to cut, or with curves too far away to measure, is outlined
    /// without them.
    pub(super) fn stroke_outline(&mut self, bp: &BezPath) -> Res<BezPath> {
        Ok(self.outline_of_line(bp, false)?.unwrap_or_default())
    }

    /// What the graphics state's line along `bp` (document space) paints, to be filled by the non-zero rule. `None`
    /// for a line with too many dashes or points to measure.
    fn painted_line(&mut self, bp: &BezPath) -> Res<Option<BezPath>> {
        // Only the outlines that are drawn depend on the size they are shown at.
        let sized = self.out.sized;
        let outline = self.outline_of_line(bp, true);
        self.out.sized = sized;
        outline
    }

    /// Makes an outline for a stretched stroke, or warns why the stroke needs the mean weight.
    fn outline_for_stroke(&mut self, bp: &BezPath) -> Res<Option<BezPath>> {
        if let Err(note) = self.out.outlines_fit(0) {
            self.out.warn(note);
            return Ok(None);
        }
        if let Some(outline) = self.outline_of_line(bp, true)? {
            let points = outline.elements().len();
            let fits = self.out.outlines_fit(points);
            self.out.outlined = self.out.outlined.saturating_add(points);
            if let Err(note) = fits {
                self.out.warn(note);
                return Ok(None);
            }
            if points < MAX_PATH {
                return Ok(Some(outline));
            }
        }
        self.out.warn(MEAN_WEIGHTS);
        Ok(None)
    }

    fn outline_of_line(&mut self, bp: &BezPath, within_limits: bool) -> Res<Option<BezPath>> {
        self.out.sized = true;
        let line = self.line();
        let k = line.outline_scale();
        let st = self.stroke_layer(k, k)?;
        // The path, the dashes and the outline count as elements, the path before it is measured.
        let points = bp.elements().len();
        self.spend_elements(points)?;
        let Some((outline, elements)) = line.outline(bp, st, within_limits) else { return Ok(None) };
        self.spend_elements(elements.saturating_sub(points))?;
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
        self.path_used();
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
            self.path_painted(op == Op::UStroke);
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
        self.path_used();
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
        self.g.path_unsure = Unsure::default();
        std::mem::take(&mut self.g.path)
    }

    /// Does painting put art in the document?
    pub(in super::super) fn paints(&self) -> bool {
        self.strokes() || (!self.g.null && self.g.mesh.is_some())
    }

    /// Does a stroke put art in the document? A mesh pattern paints only fills.
    pub(super) fn strokes(&self) -> bool {
        !self.g.null && !self.g.paint.is_none()
    }

    /// The current path is painted, as a line when `stroke`: the outlines of characters in it are in
    /// the document.
    pub(super) fn path_painted(&mut self, stroke: bool) {
        let painted = if stroke { self.strokes() } else { self.paints() };
        if painted {
            self.out.warn_unsure(self.g.path_unsure);
        }
    }

    /// The program can paint the path it receives, even after restoring from the null device.
    pub(super) fn path_used(&mut self) {
        self.out.warn_unsure(self.g.path_unsure);
    }

    /// The program can place art by the bounds of the path it receives, which leave out the outlines
    /// that can't be drawn.
    pub(super) fn path_measured(&mut self) {
        self.out.warn_unsure(Unsure { undrawn: self.g.path_unsure.undrawn, ..Unsure::default() });
    }

    pub(super) fn clip_with(&mut self, path: BezPath, rule: FillRule) {
        self.clip_with_outlines(path, rule, Unsure::default());
    }

    /// [`Self::clip_with`] of a path with the outlines of characters, which may differ from the file's
    /// as `unsure` says. Characters without outlines warn here: a clip without them can leave out art,
    /// which doesn't warn then.
    pub(super) fn clip_with_outlines(&mut self, path: BezPath, rule: FillRule, unsure: Unsure) {
        if !self.g.null {
            self.out.warn_unsure(unsure.without_outlines());
        }
        if self.out.repeats_clip(&path, rule, self.saved.len(), &self.g.clips, unsure) {
            return;
        }
        match self.out.clip(path, rule) {
            Some(c) if self.g.clips.len() < MAX_NEST => {
                self.out.unsure_clip(&c, unsure);
                self.g.clips.push(c);
                self.g.lost_clips = LostClips::default();
            }
            // On the null device no art is drawn in the clip, but the program can read its bounds.
            lost if self.g.null => {
                self.g.lost_clips.deep |= lost.is_some();
                self.g.lost_clips.unsure.include(unsure);
            }
            // A clip that isn't kept warns here, as the art drawn in it can't.
            Some(_) => {
                self.out.warn(&deep_clips());
                self.out.warn_unsure(unsure);
            }
            None => self.out.warn_unsure(unsure),
        }
        self.out.clipped(&self.g.clips);
    }

    /// No clip is in force any more.
    pub(super) fn clear_clips(&mut self) {
        self.g.clips.clear();
        self.g.lost_clips = LostClips::default();
    }

    /// The area the clip leaves, in document space (the page without a clip). The clip path read
    /// counts against the operation budget.
    pub(super) fn clip_bounds(&mut self) -> Res<Rect> {
        let (bounds, len) =
            self.g.clips.iter().rev().find_map(|c| c.region.as_ref()).map_or((self.out.frame, 0), |(p, _)| (p.bounding_box(), p.elements().len()));
        self.spend_elements(len)?;
        Ok(bounds)
    }

    /// Which of the characters whose outlines give [`Self::clip_bounds`] may differ from the file's, those of
    /// the clips that the null device didn't keep included.
    pub(super) fn clip_unsure(&self) -> Unsure {
        let kept = self.g.clips.iter().rev().find(|c| c.region.is_some()).map_or(Unsure::default(), |c| self.out.unsure_of(c));
        Unsure::together(&[kept, self.g.lost_clips.unsure])
    }
}

/// `path` without the point of a last `moveto`, which paints nothing (PLRM 3rd ed., `stroke`), such as
/// the one before a `charpath` of codes that draw no glyph.
fn without_last_point(mut path: BezPath) -> BezPath {
    while let Some(PathEl::MoveTo(_)) = path.elements().last() {
        path.pop();
    }
    path
}
