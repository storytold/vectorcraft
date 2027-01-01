//! Rotated bounding boxes. Every object keeps the angle of its own axes ([`Node::bbox_angle`])
//! through the transforms applied to it, so after a rotation its bounding box and handles stay
//! square to it: scaling by a side handle stretches it along its own width or height. Path
//! geometry is still baked; Object ▸ Transform ▸ Reset Bounding Box sets the angle back to 0.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2, normalize_deg, union_opt};

use crate::pattern::MaskScope;
use crate::{Document, Node, NodeId, NodeKind, SymbolBoxes};

/// Angles closer than this (degrees) are the same.
const EPS_DEG: f64 = 1e-6;

/// Answers of [`Node::adds_no_selection_bounds`] by member and whether an enclosing container
/// paints it, kept for one walk over a subtree.
type SelectionBoundsSeen = HashMap<(*const Node, bool), bool>;

/// A bounding box square to a frame turned by `angle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientedBox {
    /// Counter-clockwise degrees in (-180, 180]; 0: square to the page.
    pub angle: f64,
    /// The box in the turned frame: [`OrientedBox::to_doc`] places it on the page.
    pub rect: Rect,
}

impl OrientedBox {
    /// A box square to the page.
    pub fn aligned(rect: Rect) -> Self {
        Self { angle: 0.0, rect }
    }
    /// The turned frame → the page (a rotation about the page origin).
    pub fn to_doc(&self) -> Affine {
        if self.angle == 0.0 { Affine::IDENTITY } else { Affine::rotate(-self.angle.to_radians()) }
    }
    /// A page point in the turned frame.
    pub fn to_local(&self, p: Point) -> Point {
        self.to_doc().inverse() * p
    }
    /// `a`, a transform of the turned frame, as a page transform. The identity stays the identity in any frame.
    pub fn conjugate(&self, a: Affine) -> Affine {
        if self.angle == 0.0 || a == Affine::IDENTITY { a } else { self.to_doc() * a * self.to_doc().inverse() }
    }
    pub fn center(&self) -> Point {
        self.to_doc() * self.rect.center()
    }
    /// One of the 9 reference points (row-major from the box's own top-left), on the page.
    pub fn reference_point(&self, index: usize) -> Point {
        self.to_doc() * craft_geom::reference_point(self.rect, index)
    }
    /// The page-axis extents of `r` in the turned frame, for the pointer size hint.
    pub fn shown_size(&self, r: Rect) -> (f64, f64) {
        let (w, h) = (r.width(), r.height());
        let angle = self.angle.abs();
        if (angle - 90.0).abs() <= EPS_DEG {
            return (h, w);
        }
        if angle == 0.0 || angle == 180.0 {
            return (w, h);
        }
        let (sin, cos) = angle.to_radians().sin_cos();
        (cos.abs() * w + sin.abs() * h, sin.abs() * w + cos.abs() * h)
    }
    /// The corners on the page: top-left, top-right, bottom-right, bottom-left of the box itself.
    pub fn corners(&self) -> [Point; 4] {
        let r = self.rect;
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| self.to_doc() * Point::new(x, y))
    }
}

/// The angle (counter-clockwise degrees) of an object's axes after `a`: where `a` takes its x axis.
/// A mirroring `a` allows two boxes 180° apart: the one nearer the old angle (then the smaller
/// angle) is kept, so flipping an upright object keeps it upright.
pub fn transformed_angle(angle: f64, a: Affine) -> f64 {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    if (m0, m1, m2, m3) == (1.0, 0.0, 0.0, 1.0) {
        return angle;
    }
    let (s, c) = (-angle.to_radians()).sin_cos();
    let v = Vec2::new(m0 * c + m2 * s, m1 * c + m3 * s);
    // Degenerate (or non-finite) transforms leave the angle alone.
    let len = v.hypot();
    if !len.is_finite() || len <= 1e-12 {
        return angle;
    }
    // A scale that leaves the x axis far shorter than the y axis can turn it by a rounding error alone.
    // In a real turn the y axis leaves its line as well, at right angles to the x axis.
    let w = Vec2::new(m2 * c - m0 * s, m3 * c - m1 * s);
    let rounding = 4.0 * f64::EPSILON * (m0.abs() + m1.abs() + m2.abs() + m3.abs());
    let turned = (w.x * c + w.y * s).abs() > rounding && v.dot(w).abs() <= 1e-9 * len * w.hypot();
    if !turned && (v.x * s - v.y * c).abs() <= rounding && (v.x * c + v.y * s > 0.0 || a.determinant() < 0.0) {
        return angle;
    }
    let mut out = normalize_deg(-v.y.atan2(v.x).to_degrees());
    let dist = |x: f64| normalize_deg(x - angle).abs();
    if a.determinant() < 0.0 {
        let alt = normalize_deg(out + 180.0);
        let (d0, d1) = (dist(out), dist(alt));
        if d1 < d0 - EPS_DEG || ((d1 - d0).abs() <= EPS_DEG && alt.abs() < out.abs()) {
            out = alt;
        }
    }
    // Moves and scales along the object's own axes keep its angle exactly.
    if dist(out) <= EPS_DEG {
        angle
    } else if out.abs() <= EPS_DEG {
        0.0
    } else {
        out
    }
}

/// Whether `xf` tilts its axes out of perpendicular (a shear / skew).
pub fn has_shear(xf: Affine) -> bool {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let lx = a.hypot(b);
    let ly = c.hypot(d);
    lx > 1e-9 && ly > 1e-9 && (a * c + b * d).abs() > 1e-6 * lx * ly
}

/// The turn from the angle `from` to the angle `to` (degrees, in (-180, 180]): 0 when the two are the same
/// within [`EPS_DEG`] or one of them is not finite.
fn turn_between(from: f64, to: f64) -> f64 {
    let turn = normalize_deg(to - from);
    if turn.is_finite() && turn.abs() > EPS_DEG { turn } else { 0.0 }
}

/// The turn (counter-clockwise degrees) from the boxes of art placed by a symbol instance's
/// transform `xf` to the instance's own box at `angle`: 0 while the box turns with the transform,
/// otherwise the change Reset Bounding Box made to it. Under a mirroring `xf` the instance's box can
/// stand 180° from the one `xf` gives in one step ([`transformed_angle`] keeps the angle nearer the
/// one before at each step); the turn is then 180°, so the art's boxes match the instance's.
pub fn placed_turn(angle: f64, xf: Affine) -> f64 {
    turn_between(transformed_angle(0.0, xf), angle)
}

impl MaskScope {
    /// [`Node::turn_boxes`] of `n`, taken from this scope: the boxes that [`MaskScope::transform`]
    /// turns.
    pub fn turn_boxes(self, n: &mut Node, by: f64) {
        let scope = self.at(n);
        if !n.is_layer() {
            let a = normalize_deg(n.bbox_angle + by);
            n.bbox_angle = if a.abs() <= EPS_DEG { 0.0 } else { a };
        }
        for c in n.children_mut().into_iter().flatten() {
            scope.turn_boxes(Arc::make_mut(c), by);
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && scope.moves(m)
        {
            scope.mask_art().turn_boxes(Arc::make_mut(&mut m.art), by);
        }
    }
}

impl Node {
    /// Turns the box of this object, and of every object that turns with it ([`Node::transform`]:
    /// its children and the art of the opacity masks that move with it, [`MaskScope`]), by `by`
    /// degrees counter-clockwise. Layers have no box.
    pub fn turn_boxes(&mut self, by: f64) {
        MaskScope::default().turn_boxes(self, by);
    }

    /// This object's center point (Attributes panel › Show Center), symbol instances measured by
    /// their art from `symbols`: the center a live rectangle, ellipse, polygon or star was drawn
    /// about ([`LiveShape::center`](crate::LiveShape::center)), else the center of its geometric
    /// bounding box square to its own angle ([`Node::bbox_angle`]). None for an object with no
    /// bounds and no finite live-shape center.
    pub fn center_point_with(&self, symbols: &SymbolBoxes) -> Option<Point> {
        if let Some(c) = self.live_shape().and_then(crate::LiveShape::center).filter(|c| c.x.is_finite() && c.y.is_finite()) {
            return Some(c);
        }
        if self.bbox_angle == 0.0 {
            return self.geometric_bounds_with(symbols).map(|b| b.center());
        }
        let frame = OrientedBox { angle: self.bbox_angle, rect: Rect::ZERO };
        let rect = self.bounds_in_frame(symbols, frame.to_doc().inverse(), false)?;
        Some(OrientedBox { rect, ..frame }.center())
    }

    /// Bounds of this object as `a` would place it (geometric, or `visual` with its strokes),
    /// without changing it, symbol instances measured by their art from `symbols`
    /// ([`Node::geometric_bounds_with`]).
    pub fn bounds_in(&self, symbols: &SymbolBoxes, a: Affine, visual: bool) -> Option<Rect> {
        self.bounds_after_transform(symbols, a, visual, false)
    }

    /// Measure in a rotated frame. Live layouts keep their document-space placements.
    pub fn bounds_in_frame(&self, symbols: &SymbolBoxes, to_frame: Affine, visual: bool) -> Option<Rect> {
        if to_frame == Affine::IDENTITY {
            return if visual { self.visual_bounds_with(symbols) } else { self.geometric_bounds_with(symbols) };
        }
        self.bounds_after_transform(symbols, to_frame, visual, true)
    }

    /// Measures this object for sizing or moving it as a selection, in the frame `a` maps document
    /// coordinates to ([`Node::bounds_in_frame`]). Hidden members move with the object. A member
    /// clip group adds its frame when it shows art or a containing group paints it. A clip group
    /// selected on its own keeps its frame when all its contents are hidden. An unclipped group
    /// selected on its own keeps its editing bounds when no member adds to the box.
    pub fn transform_bounds_in(&self, symbols: &SymbolBoxes, a: Affine, visual: bool) -> Option<Rect> {
        self.transform_bounds_with_member_paint_in(symbols, a, visual, false)
    }

    /// Measures Transform bounds with `painted` set when an enclosing container paints the
    /// object's shape. The box includes those member shapes. The caller measures the enclosing
    /// container's strokes separately.
    pub fn transform_bounds_with_member_paint_in(&self, symbols: &SymbolBoxes, a: Affine, visual: bool, painted: bool) -> Option<Rect> {
        let bounds = self.measure_after_transform(symbols, a, visual, true, true, painted);
        // Also when a shown member has no extent, such as an empty compound path beside hidden art.
        if bounds.is_none() && matches!(self.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) {
            return self.bounds_in_frame(symbols, a, visual);
        }
        bounds
    }

    /// Returns whether this is an unclipped container with no members that add selection bounds.
    /// `painted` indicates that an enclosing container paints along its members.
    pub fn all_group_members_hidden(&self, painted: bool) -> bool {
        matches!(self.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) && {
            let painted = painted || self.appearance.paints_members();
            self.drawn_children().all(|child| child.adds_no_selection_bounds(painted))
        }
    }

    /// Returns whether this member contributes no selection bounds. A clip group or clip layer
    /// contributes its frame when it shows art or an enclosing container paints it.
    pub fn adds_no_selection_bounds(&self, painted: bool) -> bool {
        self.all_group_members_hidden(painted) || (!painted && self.is_clip_without_art())
    }

    /// [`Node::adds_no_selection_bounds`], keeping each member's answer in `seen` so one walk over
    /// a subtree asks once for each member.
    fn adds_no_selection_bounds_in(&self, painted: bool, seen: &mut SelectionBoundsSeen) -> bool {
        // Only a group or layer can leave its bounds out, and only its answer needs a subtree walk.
        if !matches!(self.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return false;
        }
        let key = (std::ptr::from_ref(self), painted);
        if let Some(&adds_none) = seen.get(&key) {
            return adds_none;
        }
        let all_hidden = matches!(self.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) && {
            let painted = painted || self.appearance.paints_members();
            self.drawn_children().all(|child| child.adds_no_selection_bounds_in(painted, seen))
        };
        let adds_none = all_hidden || (!painted && self.is_clip_without_art());
        seen.insert(key, adds_none);
        adds_none
    }

    /// Whether this object, or one of its members, is shown apart from a clipping frame. A hidden
    /// object or a guide shows nothing. An unclipped group or layer shows art when a member it
    /// draws does ([`Node::drawn_children`], an Image Trace object's source image in its source
    /// view included) or when its appearance paints a member's shape. A clip group or layer shows
    /// art when a member other than its clipping path does, when the clipping path paints a background,
    /// fill or stroke, when the group's own appearance draws a fill or stroke, or when either has visible Crop
    /// Marks. Any other object shows art.
    pub fn shows_art(&self) -> bool {
        self.visible && self.shows_drawn_art()
    }

    /// [`Node::shows_art`] in an export, which leaves template layers out: the art in them does not count.
    pub fn shows_exported_art(&self) -> bool {
        self.visible && self.shows_art_with(false)
    }

    /// [`Node::shows_art`] for an object its container draws, whatever its own visibility.
    pub(crate) fn shows_drawn_art(&self) -> bool {
        self.shows_art_with(true)
    }

    /// [`Node::shows_drawn_art`], in which the art of template layers counts only with `templates`.
    fn shows_art_with(&self, templates: bool) -> bool {
        if self.is_guide() || (!templates && self.is_template()) {
            return false;
        }
        match &self.kind {
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } => {
                let paints_members = self.appearance.paints_members();
                self.drawn_children().any(|child| child.shows_art_with(templates) || (paints_members && child.has_member_shape()))
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let Some((clip, mut members)) = crate::split_clipping_path(children) else { return false };
                // Crop Marks go around the frame whatever it holds.
                let marked = self.appearance.has_crop_marks() || clip.clip_crop_marks().is_some_and(|marks| marks.visible);
                if marked || members.any(|child| child.visible && child.shows_art_with(templates)) || self.appearance.paints_members() {
                    return true;
                }
                let paint = clip.clip_paint();
                [paint.background, paint.fill, paint.stroke].iter().flatten().any(|part| part.visible)
            }
            _ => true,
        }
    }

    /// Returns whether this visible object supplies a shape for a containing group's paint.
    fn has_member_shape(&self) -> bool {
        self.visible
            && match &self.kind {
                NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => true,
                NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => self.geometric_bounds().is_some(),
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                    self.is_compound_shape() || children.iter().any(|child| child.has_member_shape())
                }
                _ => crate::live::is_live(self),
            }
    }

    /// Whether this is a clip group or clip layer that shows no art ([`Node::shows_art`]), whatever
    /// its own visibility.
    pub(crate) fn is_clip_without_art(&self) -> bool {
        matches!(self.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. }) && !self.shows_drawn_art()
    }

    fn bounds_after_transform(&self, symbols: &SymbolBoxes, a: Affine, visual: bool, frame: bool) -> Option<Rect> {
        self.measure_after_transform(symbols, a, visual, frame, false, false)
    }

    /// Measures editing bounds, or with `selection`, selection bounds. `painted` keeps clip frames
    /// used by enclosing appearances when measuring a selection.
    fn measure_after_transform(&self, symbols: &SymbolBoxes, a: Affine, visual: bool, frame: bool, selection: bool, painted: bool) -> Option<Rect> {
        match &self.kind {
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } if frame || !self.is_layer() => {
                // The group's own strokes and contour fills paint along its members, placed by `a`
                // (as in `visual_bounds`).
                let fills = visual && self.appearance.fill_outset() > 0.0;
                let stroked = fills || (visual && self.appearance.painted_strokes().next().is_some());
                let painted = painted || (selection && self.appearance.paints_members());
                let measure = |acc, c: &Arc<Node>| {
                    if selection && c.adds_no_selection_bounds(painted) {
                        return acc;
                    }
                    let bounds = c.measure_after_transform(symbols, a, visual, frame, selection, painted);
                    let own = if stroked && frame {
                        match &c.kind {
                            NodeKind::Repeat(_) if c.visible && !c.is_guide() => {
                                let outset = self.appearance.outset();
                                bounds.map(|b| b.inflate(outset, outset))
                            }
                            _ => c.container_paint_in_frame(&self.appearance, symbols, a, fills, selection.then_some(painted)),
                        }
                    } else if stroked {
                        let mut placed = (**c).clone();
                        placed.transform(a, false);
                        placed.painted_by_container(&self.appearance, Some(symbols))
                    } else {
                        None
                    };
                    union_opt(union_opt(acc, bounds), own)
                };
                if selection {
                    self.drawn_children().fold(None, measure)
                } else {
                    self.editing_children().iter().filter(|c| !self.is_layer() || c.visible || visual).fold(None, measure)
                }
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } if !(selection && a == Affine::IDENTITY) => {
                let (clip, _) = crate::split_clipping_path(children)?;
                // A live object lays its copies out again when it moves, so the shapes of one that
                // clips only in part are evaluated where `a` places it.
                let laid_out_again = || !frame && a != Affine::IDENTITY && clip.holds_clip_in_part();
                if (clip.holds_clip_overlap() || laid_out_again()) && !(visual && clip.extras().clip_pieces) {
                    let placed = clip.in_measuring_frame(a, frame);
                    return placed.clip_box(Some(symbols));
                }
                if visual && clip.strokes_past_clip() {
                    clip.bounds_after_transform(symbols, a, true, frame)
                } else {
                    clip.clip_shapes_box(&|n| n.bounds_after_transform(symbols, a, false, frame))
                }
            }
            _ if selection && a == Affine::IDENTITY => {
                if visual {
                    self.visual_bounds_with(symbols)
                } else {
                    self.geometric_bounds_with(symbols)
                }
            }
            NodeKind::Intertwine { children } if frame => {
                children.iter().fold(None, |acc, c| union_opt(acc, c.bounds_after_transform(symbols, a, visual, frame)))
            }
            NodeKind::Blend { children, spec } if frame => {
                let keys: Vec<Option<Rect>> = children.iter().map(|key| key.bounds_after_transform(symbols, a, visual, frame)).collect();
                let spine = spec.spine.as_ref().and_then(|path| {
                    let mut path = path.clone();
                    path.transform(a);
                    path.bounds()
                });
                if visual {
                    let turned = spec.turns_steps() || !crate::pattern::keeps_axes(a);
                    let outset = crate::live::max_outset_turned(children, Some(symbols), turned);
                    crate::blend::visual_bounds((children, spec), spine, &keys, outset, Some(symbols), a, |key, visual| {
                        key.bounds_after_transform(symbols, a, visual, frame)
                    })
                } else {
                    keys.into_iter().fold(spine, union_opt)
                }
            }
            NodeKind::Repeat(repeat) if frame => repeat.bounds_in_frame(symbols, a, visual),
            NodeKind::SymbolInstance { symbol, xf } if frame && self.projection().is_none() => {
                if let Some(bounds) = symbols.live_placement_in_frame(self, symbol, *xf, a, visual) {
                    let outset =
                        if visual { self.appearance.outset() + symbols.scaled_brush_pad(self, symbol, a * *xf, Default::default) } else { 0.0 };
                    return Some(bounds.inflate(outset, outset));
                }
                self.transformed_bounds(symbols, a, visual, frame)
            }
            _ => self.transformed_bounds(symbols, a, visual, frame),
        }
    }

    /// Measure a container's inherited strokes along members in the requested frame.
    pub fn container_strokes_in_frame(&self, appearance: &crate::Appearance, symbols: &SymbolBoxes, frame: Affine) -> Option<Rect> {
        self.container_paint_in_frame(appearance, symbols, frame, false, None)
    }

    /// Measures the paint of a container's `appearance` along this member of a selection, in the
    /// frame `frame` maps document coordinates to. The box includes the container's contour fills
    /// when `fills` is set. Members that add no selection bounds ([`Node::adds_no_selection_bounds`])
    /// are left out, as the Transform box leaves them out. `painted` is set when an enclosing
    /// container paints its members' shapes.
    pub fn container_paint_on_selection_in_frame(
        &self,
        appearance: &crate::Appearance,
        symbols: &SymbolBoxes,
        frame: Affine,
        fills: bool,
        painted: bool,
    ) -> Option<Rect> {
        self.container_paint_in_frame(appearance, symbols, frame, fills, Some(painted))
    }

    /// [`Node::container_strokes_in_frame`], also measuring the container's contour fills when
    /// `fills` is set. With `selection` (whether an enclosing container paints its members'
    /// shapes), members that add no selection bounds ([`Node::adds_no_selection_bounds`]) are left
    /// out.
    fn container_paint_in_frame(
        &self,
        appearance: &crate::Appearance,
        symbols: &SymbolBoxes,
        frame: Affine,
        fills: bool,
        selection: Option<bool>,
    ) -> Option<Rect> {
        self.container_paint_walk(appearance, symbols, frame, fills, selection, &mut HashMap::new())
    }

    /// [`Node::container_paint_in_frame`], with `seen` holding the answers of
    /// [`Node::adds_no_selection_bounds_in`] so the walk asks once for each member.
    fn container_paint_walk(
        &self,
        appearance: &crate::Appearance,
        symbols: &SymbolBoxes,
        frame: Affine,
        fills: bool,
        selection: Option<bool>,
        seen: &mut SelectionBoundsSeen,
    ) -> Option<Rect> {
        let paints = appearance.painted_strokes().next().is_some() || (fills && appearance.fill_outset() > 0.0);
        if !self.visible || self.is_guide() || !paints {
            return None;
        }
        match &self.kind {
            NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } if !self.is_compound_shape() => {
                // Hidden members paint nothing, so the drawn members give the same box as all of them.
                let selection = selection.map(|painted| painted || self.appearance.paints_members());
                // A group whose members all add no selection bounds is measured by its editing
                // bounds ([`Node::transform_bounds_in`]), so the paint follows all its members.
                let selection = selection.filter(|painted| self.drawn_children().any(|c| !c.adds_no_selection_bounds_in(*painted, seen)));
                self.drawn_children()
                    .filter_map(|c| {
                        if selection.is_some_and(|painted| c.adds_no_selection_bounds_in(painted, seen)) {
                            return None;
                        }
                        c.container_paint_walk(appearance, symbols, frame, fills, selection, seen)
                    })
                    .reduce(|a, b| a.union(b))
            }
            NodeKind::Repeat(repeat) => {
                let outset = appearance.outset();
                repeat.bounds_in_frame(symbols, frame, true).map(|b| b.inflate(outset, outset))
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } if frame == Affine::IDENTITY => self.painted_by_container(appearance, Some(symbols)),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let placed = self.in_measuring_frame(frame, true);
                placed.painted_by_container(appearance, Some(symbols))
            }
            NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
            _ => {
                let outset = appearance.outset();
                self.bounds_in_frame(symbols, frame, true).map(|b| b.inflate(outset, outset))
            }
        }
    }

    fn transformed_bounds(&self, symbols: &SymbolBoxes, a: Affine, visual: bool, frame: bool) -> Option<Rect> {
        let n = self.in_measuring_frame(a, frame);
        if visual { n.visual_bounds_with(symbols) } else { n.geometric_bounds_with(symbols) }
    }

    fn in_measuring_frame(&self, a: Affine, frame: bool) -> Self {
        fn keep_stored_paths(n: &mut Node) {
            if let NodeKind::Path { live, .. } = &mut n.kind {
                // Changing axes measures the outline already stored in document space.
                *live = None;
            } else if let Some(children) = n.children_mut() {
                for c in children {
                    keep_stored_paths(Arc::make_mut(c));
                }
            }
        }

        let mut n = self.clone();
        if frame {
            keep_stored_paths(&mut n);
        }
        n.transform(a, false);
        n
    }
}

impl Document {
    /// The angle the bounding box of `ids` stands at: the `bbox_angle` they share, else 0.
    pub fn bbox_angle(&self, ids: &[NodeId]) -> f64 {
        let mut angles = ids.iter().filter_map(|id| self.node(*id)).map(|n| n.bbox_angle);
        let Some(first) = angles.next() else { return 0.0 };
        if angles.all(|a| normalize_deg(a - first).abs() <= EPS_DEG) { first } else { 0.0 }
    }
    /// The turn (counter-clockwise degrees, in (-180, 180]) that takes the bounding box of `ids` from the angle it
    /// stands at ([`Document::bbox_angle`]) to `angle`: 0 when it stands there already, within a millionth of a degree.
    pub fn turn_to(&self, ids: &[NodeId], angle: f64) -> f64 {
        turn_between(self.bbox_angle(ids), normalize_deg(angle))
    }
    /// The bounding box of `ids` square to their shared angle ([`Document::bbox_angle`]):
    /// geometric bounds, or `visual` with their strokes, symbol instances measured by their art
    /// ([`Document::bounds_of`]).
    pub fn oriented_bounds(&self, ids: &[NodeId], visual: bool) -> Option<OrientedBox> {
        let angle = self.bbox_angle(ids);
        if angle == 0.0 {
            return self.bounds_of(ids, visual).map(OrientedBox::aligned);
        }
        self.oriented_bounds_with(ids, visual, &self.symbol_boxes())
    }

    /// [`oriented_bounds`](Document::oriented_bounds) measuring symbol instances from `symbols`,
    /// a cache shared across calls: measuring many instances one by one otherwise measures their
    /// art again for each.
    pub fn oriented_bounds_with(&self, ids: &[NodeId], visual: bool, symbols: &crate::SymbolBoxes) -> Option<OrientedBox> {
        let angle = self.bbox_angle(ids);
        if angle == 0.0 {
            return self.bounds_of_with(ids, visual, symbols).map(OrientedBox::aligned);
        }
        let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
        let rect = ids.iter().filter_map(|id| self.node(*id)).fold(None, |acc, n| union_opt(acc, n.bounds_in_frame(symbols, to_local, visual)))?;
        Some(OrientedBox { angle, rect })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Appearance;
    use craft_geom::shapes;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn rot(deg: f64) -> Affine {
        Affine::rotate(-deg.to_radians())
    }

    /// A clip group whose clipping path has the appearance `look` and whose only member is hidden.
    fn clip_of_hidden_art(look: Appearance) -> Node {
        let frame = Rect::new(10.0, 20.0, 110.0, 70.0);
        let mut clip = Node::path(crate::NodeId(1), shapes::rectangle(frame), look);
        clip.set_clipping_path(true);
        let mut hidden = Node::path(crate::NodeId(2), shapes::rectangle(frame), Appearance::default_art());
        hidden.visible = false;
        Node::new(crate::NodeId(3), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(hidden)], clip: true })
    }

    /// A selected group of a clip that shows nothing and an object without an extent keeps the group's editing bounds,
    /// so Transform has a box for it.
    #[test]
    fn a_group_of_a_hidden_clip_and_an_empty_compound_path_keeps_its_box() {
        let empty = Node::new(crate::NodeId(4), NodeKind::Compound { children: vec![], rule: Default::default() });
        let children = vec![Arc::new(clip_of_hidden_art(Appearance::default())), Arc::new(empty)];
        let group = Node::new(crate::NodeId(5), NodeKind::Group { children, clip: false });
        assert!(!group.all_group_members_hidden(false), "the compound path is a shown member");
        let doc = crate::Document::new(100.0, 100.0);
        let symbols = doc.symbol_boxes();
        for a in [Affine::IDENTITY, rot(30.0)] {
            let bounds = group.transform_bounds_in(&symbols, a, false);
            assert!(bounds.is_some());
            assert_eq!(bounds, group.bounds_in_frame(&symbols, a, false));
        }
    }

    /// Crop Marks around a clipping frame are art, also when everything in the frame is hidden.
    #[test]
    fn a_clip_of_hidden_art_with_crop_marks_shows_art() {
        let marks = |visible: bool| {
            let mut look = Appearance::default();
            look.effects.push(crate::Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible });
            look
        };
        assert!(!clip_of_hidden_art(marks(false)).shows_art());
        let mut marked = clip_of_hidden_art(marks(true));
        assert!(marked.shows_art(), "marks of the clipping path");
        Arc::make_mut(&mut marked.children_mut().unwrap()[0]).visible = false;
        assert!(!marked.shows_art(), "marks of a hidden clipping path");
        let mut group = clip_of_hidden_art(Appearance::default());
        assert!(!group.shows_art());
        group.appearance = marks(true).into();
        assert!(group.shows_art(), "marks of the group");
    }

    #[test]
    fn rotations_add_and_moves_keep_the_angle() {
        assert!(close(transformed_angle(0.0, rot(45.0)), 45.0));
        assert!(close(transformed_angle(170.0, rot(20.0)), -170.0));
        assert_eq!(transformed_angle(30.0, Affine::translate((5.0, 7.0))), 30.0);
        assert_eq!(transformed_angle(45.0, rot(-45.0)), 0.0);
    }

    /// The turn of a box to an angle: none when it stands there but for rounding, or a whole number of turns away.
    #[test]
    fn a_box_turns_to_an_angle_by_the_shortest_way_and_not_at_all_when_it_stands_there() {
        let mut d = Document::new(500.0, 500.0);
        let (id, layer) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        for (stands, asked, turn) in [
            (30.0, 30.0, 0.0),
            (30.0, 390.0, 0.0),
            (30.0, -330.0, 0.0),
            (30.0, 30.0 + EPS_DEG / 2.0, 0.0),
            (30.0 - EPS_DEG / 2.0, 30.0, 0.0),
            (30.0, 30.0 + EPS_DEG * 2.0, EPS_DEG * 2.0),
            (30.0, 75.0, 45.0),
            (-170.0, 170.0, -20.0),
            (0.0, 360.0, 0.0),
            (0.0, -180.0, 180.0),
            (30.0, 1e9, -110.0),
            (30.0, f64::NAN, 0.0),
        ] {
            d.node_mut(id).unwrap().bbox_angle = stands;
            let got = d.turn_to(&[id], asked);
            assert!(close(got, turn) && (turn != 0.0 || got == 0.0), "from {stands}° to {asked}°: {got}°");
        }
        assert_eq!(d.turn_to(&[], 45.0), 45.0, "a selection of nothing stands at 0°");
    }

    /// No transform in the turned frame is none on the page, at every angle.
    #[test]
    fn the_identity_of_a_turned_frame_is_the_identity_on_the_page() {
        for angle in (-180..=180).map(f64::from) {
            assert_eq!(OrientedBox { angle, rect: Rect::ZERO }.conjugate(Affine::IDENTITY), Affine::IDENTITY, "{angle}°");
        }
    }

    #[test]
    fn the_shown_size_projects_the_scaled_box_onto_the_page() {
        let r = Rect::new(120.0, 80.0, 320.0, 200.0);
        let near_quarter = 90.0 + EPS_DEG / 2.0;
        for (angle, size) in [(0.0, (200.0, 120.0)), (near_quarter, (120.0, 200.0)), (-90.0, (120.0, 200.0)), (180.0, (200.0, 120.0))] {
            assert_eq!(OrientedBox { angle, rect: Rect::ZERO }.shown_size(r), size, "{angle}°");
        }
        for angle in [30.0, -30.0] {
            let (w, h) = OrientedBox { angle, rect: Rect::ZERO }.shown_size(r);
            let cos_30 = 3.0_f64.sqrt() / 2.0;
            assert!(close(w, 200.0 * cos_30 + 60.0) && close(h, 100.0 + 120.0 * cos_30), "{angle}°: {w} by {h}");
        }
    }

    #[test]
    fn local_scales_keep_the_angle_exactly() {
        let b = OrientedBox { angle: 45.0, rect: Rect::ZERO };
        assert_eq!(transformed_angle(45.0, b.conjugate(Affine::scale_non_uniform(3.0, 0.5))), 45.0);
        // A flip along the object's own axis keeps the box too.
        let b = OrientedBox { angle: 135.0, rect: Rect::ZERO };
        assert_eq!(transformed_angle(135.0, b.conjugate(Affine::scale_non_uniform(-1.0, 1.0))), 135.0);
        // So does a scale that leaves the x axis so short that rounding turns it.
        let b = OrientedBox { angle: 30.0, rect: Rect::ZERO };
        for x in [1e-7, -1e-7] {
            assert_eq!(transformed_angle(30.0, b.conjugate(Affine::scale_non_uniform(x, 2e6))), 30.0, "{x}");
        }
        // So does one along the page's axes for a box at a quarter turn, whose sine or cosine is not exactly 0.
        for (angle, x, y) in [(90.0, 2e6, 1e-7), (-90.0, 2e6, 1e-7), (180.0, 1e-7, 2e6)] {
            assert_eq!(transformed_angle(angle, Affine::scale_non_uniform(x, y)), angle, "{angle}°");
        }
        // So does one worked out through a turned placement, which leaves rounding errors as large as the long side's.
        let placement = OrientedBox { angle: 20.0, rect: Rect::ZERO };
        let drawn = placement.conjugate(Affine::scale_non_uniform(1e-7, 2e6));
        assert_eq!(transformed_angle(0.0, rot(20.0).inverse() * drawn * rot(20.0)), 0.0);
        // So does one that also slants the y axis along the x axis.
        assert_eq!(transformed_angle(30.0, b.conjugate(Affine::new([1e-7, 0.0, 1e6, 2e6, 0.0, 0.0]))), 30.0);
        // A real turn of an axis that short still turns the box.
        assert!((transformed_angle(0.0, rot(20.0) * Affine::scale_non_uniform(1e-7, 1.0)) - 20.0).abs() < 1e-6);
        // So does a small one, however long the y axis is.
        assert!((transformed_angle(0.0, rot(0.1) * Affine::scale_non_uniform(1e-7, 2e6)) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn page_flips_mirror_the_angle() {
        let flip_h = Affine::scale_non_uniform(-1.0, 1.0);
        let flip_v = Affine::scale_non_uniform(1.0, -1.0);
        assert_eq!(transformed_angle(0.0, flip_h), 0.0);
        assert_eq!(transformed_angle(0.0, flip_v), 0.0);
        assert!(close(transformed_angle(30.0, flip_h), -30.0));
        assert!(close(transformed_angle(30.0, flip_v), -30.0));
        // Degenerate transforms leave it alone.
        assert_eq!(transformed_angle(30.0, Affine::scale(0.0)), 30.0);
    }

    #[test]
    fn placed_turn_is_what_reset_bounding_box_took_off_the_instance() {
        let xf = Affine::translate((40.0, 10.0)) * rot(20.0) * Affine::scale_non_uniform(2.0, 0.5);
        // The box turns with the transform: no turn.
        assert_eq!(placed_turn(transformed_angle(0.0, xf), xf), 0.0);
        assert_eq!(placed_turn(0.0, Affine::scale(3.0)), 0.0);
        // Reset to 0: the placed art turns back by the 20°.
        assert!(close(placed_turn(0.0, xf), -20.0));
        // Mirrored: turned 170° and then flipped, the instance's box stands 180° from the box the
        // whole transform gives in one step, and the art turns the half turn to match it.
        let flip = Affine::scale_non_uniform(1.0, -1.0);
        let flipped = flip * rot(170.0);
        let stepwise = transformed_angle(transformed_angle(0.0, rot(170.0)), flip);
        assert!(close(stepwise, -170.0) && close(transformed_angle(0.0, flipped), 10.0));
        assert!(close(placed_turn(stepwise, flipped).abs(), 180.0));
        assert!(close(normalize_deg(placed_turn(0.0, flipped) + transformed_angle(0.0, flipped)), 0.0));
        // Degenerate and non-finite transforms turn nothing.
        assert_eq!(placed_turn(0.0, Affine::scale(0.0)), 0.0);
        assert_eq!(placed_turn(f64::NAN, xf), 0.0);
    }

    #[test]
    fn turn_boxes_turns_children_and_linked_mask_art_but_not_layers() {
        let mut d = Document::new(500.0, 500.0);
        let a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(a.clone())]);
        g.bbox_angle = 170.0;
        g.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(a.clone(), true)));
        let mut layer = (*d.layers[0]).clone();
        layer.children_mut().unwrap().push(Arc::new(g));
        layer.turn_boxes(20.0);
        assert_eq!(layer.bbox_angle, 0.0);
        let g = &layer.children().unwrap()[0];
        assert!(close(g.bbox_angle, -170.0), "wraps to (-180, 180]");
        assert!(close(g.children().unwrap()[0].bbox_angle, 20.0));
        assert!(close(g.extras().mask.as_ref().unwrap().art.bbox_angle, 20.0));
    }

    #[test]
    fn turn_boxes_turns_the_unlinked_masks_of_design_copies_in_a_graph() {
        let mut d = Document::new(500.0, 500.0);
        let mut path = || Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let unlinked = |art: Node| {
            let mut mask = crate::OpacityMask::new(art, true);
            mask.linked = false;
            Some(Box::new(mask))
        };
        // The mask of `n` and the mask inside its art.
        let mask_angles = |n: &Node| {
            let art = &n.extras().mask.as_ref().unwrap().art;
            (art.bbox_angle, art.extras().mask.as_ref().unwrap().art.bbox_angle)
        };
        let (mut held, mut copy) = (path(), path());
        held.extras_mut().mask = unlinked(path());
        copy.extras_mut().mask = unlinked(held);
        let plain = copy.clone();
        copy.extras_mut().graph_design_art = true;
        for (n, turned) in [(&copy, 20.0), (&plain, 0.0)] {
            let mut graph = Node::group(NodeId(900), vec![Arc::new(n.clone())]);
            graph.extras_mut().graph = Some(Box::default());
            graph.turn_boxes(20.0);
            let member = &graph.children().unwrap()[0];
            assert!(close(graph.bbox_angle, 20.0) && close(member.bbox_angle, 20.0));
            assert_eq!(mask_angles(member), (turned, turned), "in a graph");

            let mut child = n.clone();
            MaskScope::GRAPH.turn_boxes(&mut child, 20.0);
            assert_eq!((child.bbox_angle, mask_angles(&child)), (20.0, (turned, turned)), "a graph's child");

            let mut alone = n.clone();
            alone.turn_boxes(20.0);
            assert_eq!((alone.bbox_angle, mask_angles(&alone)), (20.0, (0.0, 0.0)), "on its own");
        }
    }

    #[test]
    fn transform_review_blend_keys_keep_their_layout_in_box_axes() {
        let mut d = Document::new(100.0, 100.0);
        let fill = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let tile = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill.clone()));
        let key = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(1.0, 1.0, 2.0, 2.0)), fill));
        let mut grid = crate::RepeatSpec::grid(vec![tile], 5.0, 5.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 2);
        let repeat = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(grid)));
        let frame = rot(90.0);
        for spine in [None, Some(shapes::rectangle(Rect::new(5.0, 0.0, 6.0, 20.0)))] {
            let expected = if spine.is_some() { 20.0 } else { 10.0 };
            let spec = crate::BlendSpec { no_spine: spine.is_none(), spine, ..Default::default() };
            let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![repeat.clone(), key.clone()], spec: Box::new(spec) });
            blend.bbox_angle = -90.0;
            let symbols = d.symbol_boxes().with_exact_geometry();
            assert!(close(blend.bounds_in(&symbols, frame, false).unwrap().width(), 25.0), "placements still lay out the transformed keys");
            for visual in [false, true] {
                let b = blend.bounds_in_frame(&symbols, frame, visual).unwrap();
                assert!(close(b.width(), expected), "visual {visual}: {b:?}");
            }
        }
    }

    #[test]
    fn inherited_repeat_strokes_use_document_layout_through_subgroups() {
        let mut d = Document::new(100.0, 100.0);
        let tile = Arc::new(Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
        ));
        let mut grid = crate::RepeatSpec::grid(vec![tile], 5.0, 5.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 2);
        let repeat = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(grid)));
        let mut nested = Arc::new(Node::group(d.alloc_id(), vec![repeat.clone()]));
        let appearance = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        let mut group = |child| {
            let mut group = Node::group(d.alloc_id(), vec![child]);
            group.appearance = appearance.clone().into();
            group
        };
        let direct = group(repeat);
        let wrapped = group(nested.clone());
        Arc::make_mut(&mut nested).visible = false;
        let hidden = group(nested);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let frame = rot(90.0);
        let direct = direct.bounds_in_frame(&symbols, frame, true).unwrap();
        let wrapped = wrapped.bounds_in_frame(&symbols, frame, true).unwrap();
        assert!((wrapped.width() - direct.width()).abs() < 1e-9, "{wrapped:?} vs {direct:?}");
        assert!(hidden.bounds_in_frame(&symbols, frame, true).unwrap().width() < wrapped.width());
    }

    #[test]
    fn a_turned_frame_holds_the_contour_fill_of_a_group() {
        use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

        let mut d = Document::new(200.0, 200.0);
        let mut unpainted = |r: Rect| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0)));
        let (bar, dot) = (unpainted(Rect::new(0.0, 0.0, 40.0, 10.0)), unpainted(Rect::new(10.0, 2.0, 12.0, 4.0)));
        let mut group = Node::group(d.alloc_id(), vec![bar]);
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let contour = GradientPaint {
            contour: Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        };
        group.appearance = Appearance::basic(Paint::Gradient(Box::new(contour)), Paint::None, 0.0).into();
        let frame = rot(90.0);
        let near = |a: Rect, b: Rect| a.origin().distance(b.origin()) < 1e-6 && (a.size() - b.size()).to_vec2().hypot() < 1e-6;
        let turned = |n: &Node, d: &Document| n.bounds_in_frame(&d.symbol_boxes(), frame, true).unwrap();
        let expected = frame.transform_rect_bbox(Rect::new(-20.0, -20.0, 60.0, 30.0));
        assert!(near(turned(&group, &d), expected), "group: {:?}, painted {expected:?}", turned(&group, &d));
        // In the art of an instance that holds a live Grid, with and without scaled strokes.
        let grid = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![dot], 1.0, 1.0)));
        let art = Node::group(d.alloc_id(), vec![Arc::new(group), Arc::new(grid)]);
        d.symbols.push(crate::Symbol { dynamic: false, name: "Glow".into(), art: Arc::new(art) });
        let mut placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Glow".into(), xf: Affine::IDENTITY });
        assert!(near(turned(&placed, &d), expected), "instance: {:?}, painted {expected:?}", turned(&placed, &d));
        placed.scale_art_strokes(2.0);
        assert!(near(turned(&placed, &d), expected), "scaled: {:?}, painted {expected:?}", turned(&placed, &d));
    }

    #[test]
    fn transform_review_inherited_strokes_measure_the_stored_live_outline() {
        use vectorcraft_color::{Color, Paint};

        let mut d = Document::new(200.0, 200.0);
        let shape = crate::LiveShape::Rectangle {
            w: 100.0,
            h: 60.0,
            radii: [22.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::rotate(0.2) * Affine::scale_non_uniform(1.5, 0.7),
        };
        let path = Node::path(d.alloc_id(), shape.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut live_path = path.clone();
        let NodeKind::Path { live, .. } = &mut live_path.kind else { panic!("expected a path") };
        *live = Some(Box::new(shape));
        let appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0);
        let frame = rot(45.0);
        let symbols = d.symbol_boxes().with_exact_geometry();
        let stroke = |node: &Node| node.container_strokes_in_frame(&appearance, &symbols, frame).unwrap();
        assert_eq!(stroke(&live_path), stroke(&path));
        assert_ne!(live_path.bounds_in(&symbols, frame, false), path.bounds_in(&symbols, frame, false), "placement still recuts corners");
    }

    #[test]
    fn oriented_bounds_hug_a_rotated_rectangle() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art())).unwrap();
        let c = Point::new(50.0, 25.0);
        d.node_mut(id).unwrap().transform(Affine::translate(c.to_vec2()) * rot(30.0) * Affine::translate(-c.to_vec2()), false);
        let b = d.oriented_bounds(&[id], false).unwrap();
        assert!(close(b.angle, 30.0));
        assert!(close(b.rect.width(), 100.0) && close(b.rect.height(), 50.0));
        assert!(b.center().distance(c) < 1e-9);
        // The page box is bigger.
        assert!(d.bounds_of(&[id], false).unwrap().width() > 100.0);
        // Grouped: the group has no angle of its own, the bounds are square to the page.
        let g = d.alloc_id();
        d.insert(Some(l), 1, Node::group(g, vec![])).unwrap();
        d.move_node(id, Some(g), 0).unwrap();
        assert_eq!(d.oriented_bounds(&[g], false).unwrap().angle, 0.0);
    }

    #[test]
    fn oriented_bounds_hug_a_rotated_symbol_instances_art() {
        let mut d = Document::new(500.0, 500.0);
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), Appearance::default_art());
        d.symbols.push(crate::Symbol { dynamic: false, name: "Bar".into(), art: std::sync::Arc::new(bar) });
        let (l, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::translate((100.0, 100.0)) })).unwrap();
        let c = Point::new(120.0, 105.0);
        d.node_mut(id).unwrap().transform(Affine::translate(c.to_vec2()) * rot(30.0) * Affine::translate(-c.to_vec2()), false);
        let b = d.oriented_bounds(&[id], false).unwrap();
        assert!(close(b.angle, 30.0));
        assert!(close(b.rect.width(), 40.0) && close(b.rect.height(), 10.0), "the bar, not the 20 × 20 square: {b:?}");
        assert!(b.center().distance(c) < 1e-9);
    }

    /// `Scaling::keep_box_angle` keeps the box angle through a shear, and its absence tracks the
    /// x-axis image as before: shear operations opt in, everything else is unchanged.
    #[test]
    fn keep_box_angle_freezes_the_box_angle() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let shear =
            Affine::translate(Vec2::new(100.0, 50.0)) * Affine::new([1.0, 0.2, 0.0, 1.0, 0.0, 0.0]) * Affine::translate(-Vec2::new(100.0, 50.0));
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art())).unwrap();
        let keep = crate::node::Scaling { keep_box_angle: true, ..Default::default() };
        d.node_mut(id).unwrap().transform(shear, keep);
        let b = d.oriented_bounds(&[id], false).unwrap();
        assert_eq!(b.angle, 0.0);
        assert!(close(b.rect.width(), 100.0) && close(b.rect.height(), 120.0), "{b:?}");
        // Without the flag the box tracks the shear, as before.
        let id2 = d.alloc_id();
        d.insert(Some(l), 1, Node::path(id2, shapes::rectangle(Rect::new(200.0, 0.0, 300.0, 100.0)), Appearance::default_art())).unwrap();
        d.node_mut(id2).unwrap().transform(shear, crate::node::Scaling::default());
        assert!(close(d.oriented_bounds(&[id2], false).unwrap().angle, -(0.2f64).atan().to_degrees()));
    }
}
