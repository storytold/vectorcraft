//! Perspective Grid: the grid model, plane homographies, overlays, and the Perspective Grid
//! (Shift+P) and Perspective Selection (Shift+V) tools.
//!
//! The grid is stored in the document (`Document.unknown["perspectiveGrid"]`) as a
//! [`PerspectiveGrid`]. Every plane is a homography `H` from plane coordinates `(u, v)` in points
//! to the page, built from homogeneous columns: `H = [c1 c2 O]` where `O` is the ground-level
//! origin (the corner where the planes meet) and `c1`/`c2` are the images of the plane axes'
//! points at infinity — a vanishing point scaled by `1/distance` for receding axes, a direction
//! for axes parallel to the picture plane. Along a receding axis `u ↦ O + (VP − O)·u/(u + d)`,
//! the projective foreshortening of a camera `d` points from the origin.
//!
//! - 1-point: Left = the flat front plane, Right = the side wall receding to `vpLeft`, Ground
//!   recedes to `vpLeft` too.
//! - 2-point: Left recedes to `vpLeft`, Right to `vpRight`, verticals stay vertical; Ground spans
//!   both vanishing points.
//! - 3-point: as 2-point, but verticals converge to `vpVertical`.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, CubicBez, ParamCurve, Point, Rect, Shape, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeBoxes, NodeId, NodeKind, PerspectiveAttachment, SymbolBoxes};

use crate::bbox::{Handle as BoxHandle, scale_for_drag};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub mod define;
pub mod infer;
pub mod view;
pub mod widget;
pub use define::{GridDefinition, Rgb, Station};

/// Key under `Document.unknown`.
pub const DOC_KEY: &str = "perspectiveGrid";

/// What [`PerspectiveGrid::attach_ends_homography`] puts on a plane by its two ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DrawnRun {
    /// A straight line, which lies along the plane's own axis when it is level or upright.
    Line,
    /// An arc drawn along the page's axes turned by `rotation` (degrees, clockwise on the page).
    Arc { rotation: f64 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plane {
    #[default]
    Left,
    Right,
    Ground,
    /// No active plane (widget key 4).
    None,
}

impl Plane {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "left" => Self::Left,
            "right" => Self::Right,
            "ground" | "horizontal" => Self::Ground,
            "none" => Self::None,
            _ => return None,
        })
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Ground => "ground",
            Self::None => "none",
        }
    }
    /// Illustrator's plane colours: left blue, right orange, ground green.
    pub fn color(self) -> [u8; 3] {
        match self {
            Self::Left => [0x33, 0x66, 0xff],
            Self::Right => [0xff, 0x8c, 0x1a],
            Self::Ground => [0x2e, 0xb8, 0x4a],
            Self::None => [0x99, 0x99, 0x99],
        }
    }
    pub const ALL: [Plane; 3] = [Plane::Left, Plane::Right, Plane::Ground];
}

/// Return the nearest 45-degree direction of `delta` in plane space, counted from the plane's x axis,
/// and `delta` projected onto that direction.
pub fn constrain_move_delta(delta: Vec2) -> (Vec2, Vec2) {
    let angle = (delta.y.atan2(delta.x) / std::f64::consts::FRAC_PI_4).round() * std::f64::consts::FRAC_PI_4;
    let direction = Vec2::new(angle.cos(), angle.sin());
    (direction, direction * (delta.x * direction.x + delta.y * direction.y))
}

/// Plane Switching widget: (plane, face quad) list and the "no plane" circle (centre, radius).
pub type WidgetGeom = (Vec<(Plane, [Point; 4])>, (Point, f64));

pub use craft_geom::Homography;

mod tools;

#[cfg(test)]
use tools::resize_cursor;
pub use tools::{PerspectiveGridTool, PerspectiveSelectionTool};

fn two() -> u8 {
    2
}
fn yes() -> bool {
    true
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// The perspective grid definition (Define Grid) plus view state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerspectiveGrid {
    /// 1, 2 or 3-point perspective.
    #[serde(default = "two")]
    pub kind: u8,
    /// Ground-level origin (where the planes meet), page coordinates.
    pub origin: [f64; 2],
    /// Horizon height (page y).
    pub horizon: f64,
    /// Left vanishing point x (the single vanishing point in 1-point perspective).
    pub vp_left: f64,
    /// Right vanishing point x.
    pub vp_right: f64,
    /// Third (vertical) vanishing point, 3-point only.
    pub vp_vertical: [f64; 2],
    /// Viewing distance (points): how fast receding axes foreshorten.
    pub distance: f64,
    /// Gridline every (points, in plane units).
    pub cell: f64,
    /// Horizontal extent of the planes (points, plane units).
    pub extent: f64,
    /// Vertical extent of the wall planes (points, plane units).
    pub height: f64,
    #[serde(default = "yes")]
    pub visible: bool,
    /// Active plane (Plane Switching widget).
    #[serde(default)]
    pub plane: Plane,
    /// Objects attached to planes (node id → plane).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attached: BTreeMap<String, Plane>,
    /// The preset the grid came from ("" = custom).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Viewing angle in degrees (two/three-point): where the station point stands between the
    /// vanishing points ([`Station`]). None for grids made before it: they foreshorten every axis
    /// by `distance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    /// The unit Define Grid measures in (a unit name, e.g. `points`, `inches`).
    #[serde(default = "define::points", skip_serializing_if = "define::is_points")]
    pub units: String,
    /// Scale: `[artboard, real world]` lengths (Define Grid's real-world lengths over this).
    #[serde(default = "define::one_to_one", skip_serializing_if = "define::is_one_to_one")]
    pub scale: [f64; 2],
    /// Gridline colours of the left, right and horizontal (ground) planes.
    #[serde(default = "define::left_rgb")]
    pub left_color: Rgb,
    #[serde(default = "define::right_rgb")]
    pub right_color: Rgb,
    #[serde(default = "define::ground_rgb")]
    pub ground_color: Rgb,
    /// Gridline opacity, 0–100 %.
    #[serde(default = "define::half")]
    pub opacity: f64,
    /// Where the left, right and horizontal planes were moved along their normals (points; 0: their
    /// place in the grid's definition): the plane widgets and `perspective.plane.move` set them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_offset: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub right_offset: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ground_offset: f64,
    /// View → Perspective Grid → Lock Grid: the grid's widgets can't be dragged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Lock Station Point: dragging one vanishing point moves the other around the station point.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lock_station: bool,
    /// Snap to Grid: art drawn or moved in perspective lands on gridlines within a quarter cell.
    #[serde(default = "yes")]
    pub snap: bool,
    /// Show Rulers: a ruler up the line where the planes meet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rulers: bool,
    /// Horizontal extent of the right plane (points, plane units); None: `extent`, as the left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent_right: Option<f64>,
    /// Automatic Plane Positioning: the point (x, y and z in the grid's frame, points, as
    /// [`Axis`] names them) the active plane passes through for now, while the other planes hide
    /// ([`infer`]). View state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inferred: Option<[f64; 3]>,
}

impl PerspectiveGrid {
    /// Illustrator-like preset for `kind` fitted to an artboard.
    pub fn preset(kind: u8, ab: Rect) -> Self {
        let (w, h) = (ab.width().max(1.0), ab.height().max(1.0));
        let kind = kind.clamp(1, 3);
        let horizon = ab.y0 + 0.42 * h;
        let ground = ab.y0 + 0.78 * h;
        let ox = if kind == 1 { ab.x0 + 0.3 * w } else { ab.x0 + 0.5 * w };
        let (vl, vr) = if kind == 1 { (ab.x0 + 0.55 * w, ab.x1) } else { (ab.x0 + 0.02 * w, ab.x1 - 0.02 * w) };
        Self {
            kind,
            origin: [ox, ground],
            horizon,
            vp_left: vl,
            vp_right: vr,
            vp_vertical: [ox, horizon - 3.0 * (ground - horizon)],
            distance: 0.5 * w,
            cell: (w / 30.0).max(1.0).round(),
            extent: 0.6 * w,
            height: (ground - ab.y0) * 0.8,
            visible: true,
            plane: Plane::Left,
            attached: BTreeMap::new(),
            name: String::new(),
            angle: None,
            units: define::points(),
            scale: define::one_to_one(),
            left_color: define::left_rgb(),
            right_color: define::right_rgb(),
            ground_color: define::ground_rgb(),
            opacity: define::half(),
            left_offset: 0.0,
            right_offset: 0.0,
            ground_offset: 0.0,
            locked: false,
            lock_station: false,
            snap: true,
            rulers: false,
            extent_right: None,
            inferred: None,
        }
    }

    /// Where `plane` is along its normal (points; 0: its place in the grid's definition): for the
    /// active plane held by Automatic Plane Positioning, where that holds it.
    pub fn offset(&self, plane: Plane) -> f64 {
        self.inferred_offset(plane).unwrap_or_else(|| self.placed_offset(plane))
    }

    /// Where `plane` was moved along its normal, Automatic Plane Positioning aside.
    pub fn placed_offset(&self, plane: Plane) -> f64 {
        match plane {
            Plane::Left => self.left_offset,
            Plane::Right => self.right_offset,
            Plane::Ground => self.ground_offset,
            Plane::None => 0.0,
        }
    }

    /// Move `plane` to `offset` along its normal.
    pub fn set_offset(&mut self, plane: Plane, offset: f64) {
        match plane {
            Plane::Left => self.left_offset = offset,
            Plane::Right => self.right_offset = offset,
            Plane::Ground => self.ground_offset = offset,
            Plane::None => {}
        }
    }

    /// The document's grid, if one was defined, with [`Self::attached`] collected from the objects.
    pub fn from_doc(doc: &Document) -> Option<Self> {
        let mut g = Self::stored(doc)?;
        g.collect_attached(doc);
        Some(g)
    }

    /// The document's grid with [`Self::attached`] collected from the objects.
    /// A missing or unreadable grid gives the hidden default grid. [`Self::readable`] reports read errors.
    pub fn effective(doc: &Document) -> Self {
        let mut g = Self::current(doc);
        g.collect_attached(doc);
        g
    }

    /// Like [`Self::effective`], returns the hidden default grid when the grid is missing or unreadable.
    /// Skips collecting attachments. [`Self::readable`] reports read errors.
    pub fn current(doc: &Document) -> Self {
        Self::try_current(doc).unwrap_or_else(|_| Self::default_grid(doc))
    }

    /// The current grid without collecting attachments or falling back on a read error.
    fn try_current(doc: &Document) -> serde_json::Result<Self> {
        Ok(Self::read(doc).transpose()?.unwrap_or_else(|| Self::default_grid(doc)))
    }

    fn default_grid(doc: &Document) -> Self {
        Self { visible: false, ..Self::normal(2, define::first_artboard(doc)) }
    }

    /// [`Self::effective`] for a command that needs the document's own grid: an error for the user when
    /// the document stores a grid that can't be read, which the default grid must not replace.
    pub fn readable(doc: &Document) -> Result<Self, String> {
        Self::unreadable(doc).map_or_else(|| Ok(Self::effective(doc)), Err)
    }

    /// Why the grid that the document stores can't be read, for the user, or `None` when it can be or the
    /// document stores none.
    pub fn unreadable(doc: &Document) -> Option<String> {
        let cause = Self::read(doc)?.err()?;
        Some(format!("the perspective grid in this document can't be read ({cause}). Choose a grid preset or use Define Grid to replace it"))
    }

    /// The grid as stored, when it can be read. Its `attached` holds what files from before attachments
    /// were kept on the objects recorded.
    fn stored(doc: &Document) -> Option<Self> {
        Self::read(doc)?.ok()
    }

    /// The value that the document stores for its grid, read as a grid of one to three vanishing points;
    /// `None` without one.
    fn read(doc: &Document) -> Option<serde_json::Result<Self>> {
        let grid = Self::deserialize(doc.unknown.get(DOC_KEY)?);
        Some(grid.and_then(|g| match g.kind {
            1..=3 => Ok(g),
            kind => Err(serde::de::Error::custom(format!("kind must be 1, 2 or 3, not {kind}"))),
        }))
    }

    fn collect_attached(&mut self, doc: &Document) {
        doc.walk(|n| {
            if let Some((pl, _)) = attachment(n) {
                self.attached.insert(n.id.0.to_string(), pl);
            }
        });
    }

    /// Store into the document. Attachments live on the objects: the stored grid keeps none.
    pub fn store(&self, doc: &mut Document) {
        self.adopt_stored_attachments(doc);
        let mut g = self.clone();
        g.attached.clear();
        if let Ok(v) = serde_json::to_value(&g) {
            doc.unknown.insert(DOC_KEY.into(), v);
        }
    }

    /// Move the attachments a grid stored before they were kept on the objects onto the objects,
    /// unless this grid no longer has them (released since); ids of deleted objects are dropped.
    pub fn adopt_stored_attachments(&self, doc: &mut Document) {
        let Some(old) = Self::stored(doc) else { return };
        for (k, pl) in &old.attached {
            if self.attached.get(k) != Some(pl) {
                continue;
            }
            if let Some(n) = k.parse::<u64>().ok().and_then(|id| doc.node_mut(NodeId(id)))
                && n.extras().perspective.is_none()
            {
                n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment::new(pl.id(), 0.0)));
            }
        }
        if let Some(v) = doc.unknown.get_mut(DOC_KEY).and_then(Value::as_object_mut) {
            v.remove("attached");
        }
    }

    /// Definition only (for tool previews and the Define Grid dialog).
    pub fn definition_json(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.remove("attached");
        }
        v
    }

    /// Merge `patch` (any subset of the fields) into this grid.
    pub fn merged(&self, patch: &Value) -> Result<Self, String> {
        let mut v = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if let (Some(o), Some(p)) = (v.as_object_mut(), patch.as_object()) {
            for (k, val) in p {
                // Automatic Plane Positioning's point is `perspective.plane.infer`'s to set.
                if k == "ids" || k == "attached" || k == "inferred" {
                    continue;
                }
                o.insert(k.clone(), val.clone());
            }
        }
        let mut g: Self = serde_json::from_value(v).map_err(|e| e.to_string())?;
        g.reconcile(self, patch);
        g.keep_positioning_valid();
        g.validate()?;
        Ok(g)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=3).contains(&self.kind) {
            return Err("kind must be 1, 2 or 3".into());
        }
        let nums = [
            self.origin[0],
            self.origin[1],
            self.horizon,
            self.vp_left,
            self.vp_right,
            self.vp_vertical[0],
            self.vp_vertical[1],
            self.distance,
            self.cell,
            self.extent,
            self.height,
        ];
        if nums.iter().chain(self.inferred.iter().flatten()).any(|v| !v.is_finite() || v.abs() > 4.0e6) {
            return Err("grid values must be finite".into());
        }
        if self.distance <= 0.0 || self.cell <= 0.0 || self.extent <= 0.0 || self.height <= 0.0 {
            return Err("distance, cell, extent and height must be positive".into());
        }
        if (self.origin[1] - self.horizon).abs() < 1e-6 {
            return Err("ground level must differ from the horizon".into());
        }
        // A moved plane stays in front of the viewer, both where Automatic Plane Positioning holds
        // it and in its own place, which it goes back to.
        let behind = |p: Plane, d: f64| self.axes(p).is_some_and(|[.., n]| 1.0 + d * self.axis_col(n)[2] <= 1e-9);
        let bad = |p: Plane, d: f64| !d.is_finite() || d.abs() > MAX_DEPTH || behind(p, d);
        if Plane::ALL.iter().any(|p| bad(*p, self.offset(*p)) || bad(*p, self.placed_offset(*p))) {
            return Err("a plane is moved too far (behind the viewer)".into());
        }
        self.validate_definition()
    }

    pub fn planes(&self) -> [Plane; 3] {
        Plane::ALL
    }

    /// The image of `axis`'s point at infinity: a vanishing point scaled by `1/distance` for a
    /// receding axis, a direction for an axis parallel to the picture plane.
    fn axis_col(&self, axis: Axis) -> [f64; 3] {
        // Each receding axis foreshortens by the viewer's distance to its vanishing point.
        let (ll, lr, lu) = self.foreshortening();
        match axis {
            Axis::X if self.kind == 1 => [1.0, 0.0, 0.0],
            Axis::X => [self.vp_right * lr, self.horizon * lr, lr],
            Axis::Y if self.kind == 3 => [self.vp_vertical[0] * lu, self.vp_vertical[1] * lu, lu],
            Axis::Y => [0.0, -1.0, 0.0],
            Axis::Z => [self.vp_left * ll, self.horizon * ll, ll],
        }
    }

    /// A plane's axes: `[u, v, normal]`.
    pub fn axes(&self, plane: Plane) -> Option<[Axis; 3]> {
        Some(match (self.kind, plane) {
            (_, Plane::None) => return None,
            (1, Plane::Left) => [Axis::X, Axis::Y, Axis::Z],
            (1, Plane::Right) => [Axis::Z, Axis::Y, Axis::X],
            (_, Plane::Left) => [Axis::Z, Axis::Y, Axis::X],
            (_, Plane::Right) => [Axis::X, Axis::Y, Axis::Z],
            (_, Plane::Ground) => [Axis::X, Axis::Z, Axis::Y],
        })
    }

    /// The homography of `plane` where it is now (plane coordinates in points → page).
    pub fn homography(&self, plane: Plane) -> Option<Homography> {
        self.homography_at(plane, self.offset(plane))
    }

    /// The homography of the plane parallel to `plane` that lies `depth` points along its normal
    /// (`None` behind the viewer).
    pub fn homography_at(&self, plane: Plane, depth: f64) -> Option<Homography> {
        let [u, v, n] = self.axes(plane)?;
        self.frame_homography(u, v, (n, depth))
    }

    /// The plane spanned by axes `u` and `v` through the point `at.1` along axis `at.0`.
    fn frame_homography(&self, u: Axis, v: Axis, at: (Axis, f64)) -> Option<Homography> {
        if !at.1.is_finite() {
            return None;
        }
        let c = self.axis_col(at.0);
        let o = [self.origin[0] + at.1 * c[0], self.origin[1] + at.1 * c[1], 1.0 + at.1 * c[2]];
        if o[2] <= 1e-9 {
            return None;
        }
        let h = Homography::from_cols(self.axis_col(u), self.axis_col(v), o);
        (h.det().abs() > 1e-15).then_some(h)
    }

    /// The plane-space offset between page points `from` and `to` on `plane` at `depth`.
    pub fn plane_delta(&self, plane: Plane, depth: f64, from: Point, to: Point) -> Option<Vec2> {
        let hi = self.homography_at(plane, depth)?.inverse()?;
        Some(hi.apply(to)? - hi.apply(from)?)
    }

    /// The depth an object on `plane` at `depth` dragged from `from` to `to` perpendicular to its
    /// plane reaches: the pointer is read on the plane through the drag start that holds the
    /// normal and the plane's v axis.
    pub fn depth_at(&self, plane: Plane, depth: f64, from: Point, to: Point) -> Option<f64> {
        let [u, v, n] = self.axes(plane)?;
        let q = self.homography_at(plane, depth)?.inverse()?.apply(from)?;
        let ci = self.frame_homography(n, v, (u, q.x))?.inverse()?;
        let d = depth + (ci.apply(to)?.x - ci.apply(from)?.x);
        (d.is_finite() && d.abs() <= MAX_DEPTH).then_some(d)
    }

    /// The page map of plane-space affine map `m` for art on `plane` at `depth`, then moved `dz`
    /// along the plane's normal: `H(depth + dz) · m · H(depth)⁻¹`.
    pub fn transform_map(&self, plane: Plane, depth: f64, m: Affine, dz: f64) -> Option<Homography> {
        let h = self.homography_at(plane, depth)?;
        let to = self.homography_at(plane, depth + dz)?;
        to.checked_then_after(&Homography::from_affine(m))?.checked_then_after(&h.inverse()?)
    }

    /// Where object `id` is attached (plane, depth): its own record, else the one a grid stored
    /// before attachments were kept on the objects.
    pub fn attachment_of(&self, doc: &Document, id: NodeId) -> Option<(Plane, f64)> {
        doc.node(id).and_then(attachment).or_else(|| self.attached_plane(id).map(|p| (p, 0.0)))
    }

    /// The first attached object with bounds on its plane sets the plane and depth. Return these
    /// with the combined plane-space bounds of the attached objects in `ids` on that plane.
    /// Type is measured by its own box on the plane, symbol instances by the box of their symbols' art
    /// there, and images and placed documents by their frame. Leave out objects past the horizon.
    pub fn plane_bounds(&self, doc: &Document, ids: &[NodeId]) -> Option<(Plane, f64, Rect)> {
        let boxes = doc.node_boxes();
        let mut out: Option<(Plane, f64, Rect)> = None;
        for id in ids {
            let Some((pl, depth)) = self.attachment_of(doc, *id) else { continue };
            if out.is_some_and(|o| o.0 != pl) {
                continue;
            }
            let Ok(Some(b)) = self.bounds_at(doc, *id, (pl, depth), &boxes) else { continue };
            out = Some(match out {
                Some((p, d, r)) => (p, d, r.union(b)),
                None => (pl, depth, b),
            });
        }
        out
    }

    /// The bounds of object `id` on the plane and at the depth `at`; `None` when it has no geometry.
    fn bounds_at(&self, doc: &Document, id: NodeId, at: (Plane, f64), boxes: &NodeBoxes) -> Result<Option<Rect>, PastHorizon> {
        let hi = self.homography_at(at.0, at.1).and_then(|h| h.inverse()).ok_or(PastHorizon)?;
        doc.node(id).map_or(Ok(None), |n| mapped_bounds(n, &hi, boxes.of(n)))
    }

    /// The objects among the `targets` of a selection ([`Self::selection_targets`]) that an edit of the
    /// selection leaves as they are: the ones that reach past the horizon of their plane, which
    /// [`Self::plane_bounds`] leaves out of the perspective box. None when that leaves no object to
    /// edit, or only attached ones without geometry. An object that is not in perspective yet counts as
    /// one before the horizon: the edit attaches it.
    pub fn left_out(&self, doc: &Document, targets: &[NodeId]) -> Vec<NodeId> {
        if targets.len() < 2 {
            return vec![];
        }
        let boxes = doc.node_boxes();
        let (mut past, mut others) = (vec![], false);
        for id in targets {
            match self.attachment_of(doc, *id).map(|at| self.bounds_at(doc, *id, at, &boxes)) {
                Some(Err(PastHorizon)) => past.push(*id),
                Some(Ok(None)) => {}
                Some(Ok(Some(_))) | None => others = true,
            }
        }
        if others { past } else { vec![] }
    }

    /// The `targets` of a selection that an edit of the selection acts on: all of them but the ones
    /// [`Self::left_out`].
    pub fn editable_together(&self, doc: &Document, mut targets: Vec<NodeId>) -> Vec<NodeId> {
        let out: HashSet<_> = self.left_out(doc, &targets).into_iter().collect();
        targets.retain(|id| !out.contains(id));
        targets
    }

    /// The objects that an edit of `ids` in perspective acts on, in the order first listed,
    /// each once. Follow compound path parents while the parent is in perspective or the current
    /// object is unattached. An object inside another target goes with that target on any plane.
    pub fn edit_targets(&self, doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
        let paths = doc.index_paths(ids.iter().copied());
        let in_perspective = |id: NodeId| self.attachment_of(doc, id).is_some();
        let mut listed = HashSet::new();
        // Each target with the objects above it, from its layer down.
        let mut lines: Vec<(NodeId, Vec<NodeId>)> = vec![];
        for id in ids {
            let Some(path) = paths.get(id) else { continue };
            let Some(mut above) = doc.ancestry_at(path) else { continue };
            above.pop();
            let mut target = *id;
            while let Some(parent) = doc.node_at(&path[..above.len()]) {
                if !matches!(parent.kind, NodeKind::Compound { .. }) || (in_perspective(target) && !in_perspective(parent.id)) {
                    break;
                }
                target = parent.id;
                above.pop();
            }
            if listed.insert(target) {
                lines.push((target, above));
            }
        }
        let outermost = lines.into_iter().filter(|(_, above)| !above.iter().any(|a| listed.contains(a)));
        outermost.map(|(id, _)| id).collect()
    }

    /// The selection's edit targets, omitting layers and any selected objects that went with them.
    pub fn selection_targets(&self, doc: &Document, selected: &[NodeId]) -> Vec<NodeId> {
        let mut targets = self.edit_targets(doc, selected);
        targets.retain(|id| doc.node(*id).is_some_and(|n| !n.is_layer()));
        targets
    }

    /// The objects that a resize of the selection `ids` in perspective scales: the ones of
    /// [`Self::edit_targets`] at any depth on the plane returned by applying [`Self::plane_bounds`]
    /// to those targets. Returns `None` when there is no such box.
    pub fn resized_together(&self, doc: &Document, ids: &[NodeId]) -> Option<Vec<NodeId>> {
        let mut targets = self.edit_targets(doc, ids);
        let (plane, ..) = self.plane_bounds(doc, &targets)?;
        targets.retain(|id| self.attachment_of(doc, *id).is_some_and(|(pl, _)| pl == plane));
        Some(targets)
    }

    /// Plane-coordinate extent of a plane: the left plane is `extent` wide, the right one
    /// [`Self::right_extent`]; the ground spans both (one-point: the front plane's width by the
    /// side wall's depth).
    pub fn domain(&self, plane: Plane) -> Rect {
        match (plane, self.kind) {
            (Plane::Ground, 1) => Rect::new(0.0, 0.0, self.extent, self.right_extent()),
            (Plane::Ground, _) => Rect::new(0.0, 0.0, self.right_extent(), self.extent),
            (Plane::Right, _) => Rect::new(0.0, 0.0, self.right_extent(), self.height),
            _ => Rect::new(0.0, 0.0, self.extent, self.height),
        }
    }

    /// The right plane's horizontal extent.
    pub fn right_extent(&self) -> f64 {
        self.extent_right.unwrap_or(self.extent)
    }

    /// Page → plane coordinates.
    pub fn to_plane(&self, plane: Plane, p: Point) -> Option<Point> {
        self.homography(plane)?.inverse()?.apply(p)
    }
    /// Plane → page coordinates.
    pub fn to_page(&self, plane: Plane, q: Point) -> Option<Point> {
        self.homography(plane)?.apply(q)
    }

    /// The map that puts flat art with bounds `b` onto `plane`: an axis-aligned affine map sends
    /// `b` to the plane rectangle whose opposite corners project to `b`'s top-left and
    /// bottom-right, then the plane homography projects it (so a drawn rectangle keeps the two
    /// corners the user dragged between).
    pub fn attach_map(&self, plane: Plane, b: Rect) -> Option<impl Fn(Point) -> Option<Point> + use<>> {
        let h = self.attach_homography(plane, b, false)?;
        Some(move |p: Point| h.apply(p))
    }

    /// [`Self::attach_map`]; with `snap` the corners land on the nearest gridlines (Snap to Grid,
    /// [`Self::snap_corners`]).
    pub fn attach_map_with(&self, plane: Plane, b: Rect, snap: bool) -> Option<impl Fn(Point) -> Option<Point> + use<>> {
        let h = self.attach_homography(plane, b, snap)?;
        Some(move |p: Point| h.apply(p))
    }

    /// [`Self::attach_map_with`] as one projective map.
    pub fn attach_homography(&self, plane: Plane, b: Rect, snap: bool) -> Option<Homography> {
        let h = self.homography(plane)?;
        let hi = h.inverse()?;
        let (a, c) = (hi.apply(Point::new(b.x0, b.y0))?, hi.apply(Point::new(b.x1, b.y1))?);
        let [a, c] = if snap { self.snap_corners(a, c) } else { [a, c] };
        let sx = if b.width().abs() > 1e-9 { (c.x - a.x) / b.width() } else { 1.0 };
        let sy = if b.height().abs() > 1e-9 { (c.y - a.y) / b.height() } else { sx.abs() * if c.y < a.y { -1.0 } else { 1.0 } };
        let sx = if b.width().abs() > 1e-9 { sx } else { sy.abs() };
        let m = Affine::new([sx, 0.0, 0.0, sy, a.x - b.x0 * sx, a.y - b.y0 * sy]);
        h.checked_then_after(&Homography::from_affine(m))
    }

    /// The map that puts a flat line or arc running from the page point `p` to `q` onto `plane`
    /// with both ends kept where they are, whichever way it runs. A line that is level or upright on
    /// the page lies along the plane's own axis instead: `p` stays, and the other end is as far
    /// along that axis as `q`. Both ends are kept if aligning the line would collapse it or put
    /// its second end beyond the horizon. An arc is scaled along the plane's axes turned as the
    /// page's axes it was drawn along are, as [`Self::attach_homography`] scales a box with these two
    /// corners; one that runs along one of those axes is straight, and is placed as a slanted line
    /// is. One whose ends are level on the plane is its chord, as a level one on a flat page is.
    /// With `snap`, the ends land on the nearest gridlines and stay apart ([`Self::snap_run`], or
    /// [`Self::snap_corners`] for a curved arc, which moves whole when that would leave it less than
    /// half its size along one of its axes). `None` when `p` and `q` are the same point (within
    /// two millionths of a point), or a drawn end is beyond the plane's horizon.
    pub fn attach_ends_homography(&self, plane: Plane, [p, q]: [Point; 2], run: DrawnRun, snap: bool) -> Option<Homography> {
        let h = self.homography(plane)?;
        let hi = h.inverse()?;
        let (a, c) = (hi.apply(p)?, hi.apply(q)?);
        let page = q - p;
        if page.hypot() <= 2e-6 {
            return None;
        }
        // On a plane whose axes turn the other way than the page's, the same turn is backward.
        let mirrored = h.det() < 0.0;
        // How far a curved arc's axes are turned, and its box along them.
        let curved = match run {
            DrawnRun::Line => None,
            DrawnRun::Arc { rotation } => {
                let size = craft_geom::rotate_deg(-rotation) * page.to_point();
                (size.x.abs() > 1e-6 && size.y.abs() > 1e-6).then_some((rotation, size))
            }
        };
        let (a, m) = if let Some((rotation, size)) = curved {
            let on_plane = if mirrored { -rotation } else { rotation };
            let turned = |[a, c]: [Point; 2]| craft_geom::rotate_deg(-on_plane) * (c - a).to_point();
            let drawn = [a, c];
            let mut placed = drawn;
            if snap {
                placed = self.snap_corners(a, c);
                // Turned axes are not the gridlines', so ends that snap one by one can still flatten
                // the arc or bend it the other way: such an arc moves whole, its nearer edge on each
                // axis onto a gridline.
                let (was, now) = (turned(drawn), turned(placed));
                let shrinks = |was: f64, now: f64| now * was < 0.5 * was * was;
                if shrinks(was.x, now.x) || shrinks(was.y, now.y) {
                    let by = self.snap_offset(Rect::from_points(a, c), Vec2::ZERO);
                    placed = drawn.map(|e| e + by);
                }
            }
            let (a, to) = (placed[0], turned(placed));
            let scale = Affine::scale_non_uniform(to.x / size.x, to.y / size.y);
            (a, craft_geom::rotate_deg(on_plane) * scale * craft_geom::rotate_deg(-rotation))
        } else {
            let along = match run {
                DrawnRun::Line if page.y.abs() <= 1e-6 => Point::new(c.x, a.y),
                DrawnRun::Line if page.x.abs() <= 1e-6 => Point::new(a.x, c.y),
                _ => c,
            };
            // Keep the drawn end if alignment would collapse the line or cross the horizon.
            let c = if h.apply(along).is_none_or(|e| (e - p).hypot() <= 1e-6 * page.hypot()) { c } else { along };
            let [a, c] = if snap { self.snap_run(a, c) } else { [a, c] };
            let flat = c - a;
            let k = flat.hypot() / page.hypot();
            let scale = Affine::scale_non_uniform(k, if mirrored { -k } else { k });
            (a, Affine::rotate(flat.atan2()) * scale * Affine::rotate(-page.atan2()))
        };
        let m = Affine::translate(a.to_vec2()) * m * Affine::translate(-p.to_vec2());
        h.checked_then_after(&Homography::from_affine(m))
    }

    /// The map that puts existing flat art with bounds `b` onto `plane` keeping its proportions
    /// (Attach to Active Plane): `b`'s top-left corner stays where it is, and the art lies along the
    /// plane's axes with one scale for both, each axis turned so that right and down on the page
    /// stay right and down at that corner. The scale is the plane-space length of `b`'s longer side
    /// measured between its top-left and bottom-right corners, over that side's length on the page;
    /// a collapsed extent uses the other axis, and a box with no size keeps plane units. `None`
    /// when the plane cannot hold `b`: beyond the
    /// horizon, or a scale that is not finite or not above 1e-12.
    pub fn keep_shape_homography(&self, plane: Plane, b: Rect) -> Option<Homography> {
        let h = self.homography(plane)?;
        let hi = h.inverse()?;
        let tl = Point::new(b.x0, b.y0);
        let a = hi.apply(tl)?;
        let c = hi.apply(Point::new(b.x1, b.y1))?;
        let sx = if h.apply(a + Vec2::new(1.0, 0.0))?.x < tl.x { -1.0 } else { 1.0 };
        let sy = if h.apply(a + Vec2::new(0.0, 1.0))?.y < tl.y { -1.0 } else { 1.0 };
        let (w, ht) = (b.width().abs(), b.height().abs());
        let scale = |span: f64, length: f64| (length > 0.0).then(|| span.abs() / length).filter(|k| k.is_finite() && *k > 1e-12);
        let (u, v) = (scale(c.x - a.x, w), scale(c.y - a.y, ht));
        let k = if w == 0.0 && ht == 0.0 {
            1.0
        } else if w >= ht {
            u.or(v)?
        } else {
            v.or(u)?
        };
        let m = Affine::new([sx * k, 0.0, 0.0, sy * k, a.x - sx * k * b.x0, a.y - sy * k * b.y0]);
        h.checked_then_after(&Homography::from_affine(m))
    }

    /// The map that puts flat art drawn at `at` onto `plane` keeping its sizes in plane units (a
    /// click-to-size shape dialog's shape): `at` stays where it is, and right and down on the page
    /// go the ways the plane's axes run on the page there.
    /// With `snap` the click lands on the nearest gridline intersection (Snap to Grid).
    pub fn size_homography(&self, plane: Plane, at: Point, snap: bool) -> Option<Homography> {
        let h = self.homography(plane)?;
        let q = h.inverse()?.apply(at)?;
        let q = if snap { self.snap_plane(q) } else { q };
        let at = h.apply(q)?;
        let sx = if h.apply(q + Vec2::new(1.0, 0.0))?.x < at.x { -1.0 } else { 1.0 };
        let sy = if h.apply(q + Vec2::new(0.0, 1.0))?.y < at.y { -1.0 } else { 1.0 };
        let m = Affine::new([sx, 0.0, 0.0, sy, q.x - sx * at.x, q.y - sy * at.y]);
        h.checked_then_after(&Homography::from_affine(m))
    }

    /// The map that slides art lying on `plane` by the plane-space offset between `from` and `to`.
    pub fn move_map(&self, plane: Plane, from: Point, to: Point) -> Option<impl Fn(Point) -> Option<Point> + use<>> {
        let hi = self.homography(plane)?.inverse()?;
        self.move_map_by(plane, hi.apply(to)? - hi.apply(from)?)
    }

    /// The plane object `id` is attached to, as collected by [`Self::from_doc`].
    pub fn attached_plane(&self, id: NodeId) -> Option<Plane> {
        self.attached.get(&id.0.to_string()).copied()
    }

    /// Grid lines of `plane` (page space).
    pub fn lines(&self, plane: Plane) -> Vec<(Point, Point)> {
        let Some(h) = self.homography(plane) else { return vec![] };
        let d = self.domain(plane);
        let mut out = vec![];
        let (w, h_len) = (d.width(), d.height());
        let Some(((su, nu), (sv, nv))) = self.line_steps(plane) else { return out };
        for i in 0..=nu {
            let u = i as f64 * su;
            if let (Some(a), Some(b)) = (h.apply(Point::new(u, 0.0)), h.apply(Point::new(u, h_len))) {
                out.push((a, b));
            }
        }
        for i in 0..=nv {
            let v = i as f64 * sv;
            if let (Some(a), Some(b)) = (h.apply(Point::new(0.0, v)), h.apply(Point::new(w, v))) {
                out.push((a, b));
            }
        }
        out
    }

    /// How the gridlines of `plane` are spaced as drawn: (step, the number of the last line) along
    /// its u and its v axis. `None` for a grid without lines.
    pub(crate) fn line_steps(&self, plane: Plane) -> Option<((f64, usize), (f64, usize))> {
        let d = self.domain(plane);
        // A stored grid is not checked: no spacing, or an extent that isn't a number, has no lines.
        let (w, h_len) = (d.width(), d.height());
        if !(self.cell.is_finite() && self.cell > 0.0 && w.is_finite() && h_len.is_finite()) {
            return None;
        }
        let step = |len: f64| {
            let mut s = self.cell;
            #[allow(clippy::while_float, reason = "a spacing above zero doubles at most about 2,100 times")]
            while len / s > 120.0 {
                s *= 2.0;
            }
            s
        };
        let (su, sv) = (step(w), step(h_len));
        // Counted, not summed: a count in whole lines (at most 121 a way). The fixed 1e-9
        // tolerance can inflate the count when the whole domain is far smaller than it, so the
        // bound is capped on its own, before any loop runs.
        let count = |len: f64, s: f64| ((len + 1e-9) / s).floor().clamp(0.0, 120.0) as usize;
        Some(((su, count(w, su)), (sv, count(h_len, sv))))
    }

    /// Plane Switching widget geometry in the first artboard's top-left corner (headless): (plane,
    /// quad) faces and the "no plane" circle (centre, r). See [`Self::widget_at`].
    pub fn widget(&self, doc: &Document, tol: f64) -> WidgetGeom {
        self.widget_at(doc, tol, widget::WidgetPlace::default())
    }

    /// Which widget control is at `p` (headless placement, see [`Self::widget`]).
    pub fn widget_hit(&self, doc: &Document, tol: f64, p: Point) -> Option<widget::WidgetHit> {
        self.widget_hit_at(doc, tol, widget::WidgetPlace::default(), p)
    }

    /// The left, right and horizontal plane widgets: where each sits (on its plane: the middle of a
    /// wall's ground edge, the middle of the horizontal plane). A hidden plane has none.
    pub fn plane_widgets(&self) -> Vec<(Plane, Point)> {
        let e = self.extent / 2.0;
        self.shown_planes()
            .into_iter()
            .filter_map(|pl| {
                let q = if pl == Plane::Ground { Point::new(e, e) } else { Point::new(e, 0.0) };
                Some((pl, self.homography(pl)?.apply(q)?))
            })
            .collect()
    }
}

/// Dragging a plane widget: the plane moves along its normal by as much as the pointer moved along
/// it (from the widget, wherever on it the press was).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneDrag {
    pub plane: Plane,
    anchor: Point,
    press: Point,
    offset: f64,
    /// The last preview copied the objects on the plane ([`ToolContext::drag_copies`]).
    copies: bool,
}

impl PlaneDrag {
    /// The plane widget within `tol` of `p` (drawn grids only).
    pub fn hit(g: &PerspectiveGrid, tol: f64, p: Point) -> Option<Self> {
        if !g.visible {
            return None;
        }
        let (plane, anchor) = g.plane_widgets().into_iter().find(|(_, q)| q.distance(p) <= tol)?;
        Some(Self { plane, anchor, press: p, offset: g.offset(plane), copies: false })
    }

    /// The preview for the pointer at `p`: Shift moves the objects on the plane with it, Alt copies
    /// them.
    pub fn preview(&mut self, cx: &ToolContext, g: &PerspectiveGrid, p: Point, m: Mods) -> Option<Action> {
        let offset = g.depth_at(self.plane, self.offset, self.anchor, self.anchor + (p - self.press))?;
        self.copies = cx.drag_copies(m.alt, self.copies);
        let objects = if self.copies {
            "copy"
        } else if m.shift {
            "move"
        } else {
            "none"
        };
        Some(Action::Preview("perspective.plane.move".into(), json!({"plane": self.plane.id(), "offset": offset, "objects": objects})))
    }

    /// The plane options dialog a double-click on the widget opens.
    pub fn options(&self) -> Action {
        Action::Dialog(PLANE_DIALOG.into(), json!({"plane": self.plane.id()}))
    }
}

/// The dialog kind of a plane's options (double-click its widget).
pub const PLANE_DIALOG: &str = "perspectivePlane";

/// The plane widgets as drawn: a diamond in each plane's colour.
fn plane_widget_overlays(g: &PerspectiveGrid, tol: f64) -> Vec<Overlay> {
    let r = 5.0 * tol;
    g.plane_widgets()
        .into_iter()
        .flat_map(|(pl, p)| {
            let [cr, cg, cb] = pl.color();
            let quad = [Point::new(p.x, p.y - r), Point::new(p.x + r, p.y), Point::new(p.x, p.y + r), Point::new(p.x - r, p.y)];
            [
                Overlay::Highlight { quad, color: [cr, cg, cb, 220] },
                Overlay::Path { path: super::diamond(p, r), color: [0x20, 0x20, 0x20], width: 1.0, dashed: false },
            ]
        })
        .collect()
}

/// How far (points) along a plane's normal objects and planes may go.
pub const MAX_DEPTH: f64 = 1.0e6;

/// An axis of the grid's 3-D frame: Y is up, X and Z recede to the right and left vanishing points
/// (in 1-point perspective X is the flat horizontal and Z recedes to the vanishing point).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// The plane and depth object `n` is attached to (its own record).
pub fn attachment(n: &Node) -> Option<(Plane, f64)> {
    let a = n.extras().perspective.as_deref()?;
    Plane::parse(&a.plane).filter(|p| *p != Plane::None).map(|p| (p, a.depth))
}

/// The objects in perspective that aren't inside another one: (id, plane, depth).
pub fn attached_roots(doc: &Document) -> Vec<(NodeId, Plane, f64)> {
    fn visit(n: &Node, out: &mut Vec<(NodeId, Plane, f64)>) {
        match attachment(n) {
            Some((pl, depth)) => out.push((n.id, pl, depth)),
            None => n.children().into_iter().flatten().for_each(|c| visit(c, out)),
        }
    }
    let mut out = vec![];
    for l in &doc.layers {
        visit(l, &mut out);
    }
    out
}

/// Attach `n` to `plane` at `depth` (type and symbols keep their projection).
pub fn set_attachment(n: &mut Node, plane: Plane, depth: f64) {
    let mut extras = n.extras_mut();
    let rec = extras.perspective.get_or_insert_with(Default::default);
    rec.plane = plane.id().into();
    rec.depth = if depth.is_finite() { depth } else { 0.0 };
}

/// Release `n` from the grid (Release with Perspective): it keeps its look, type and symbols their
/// projection.
pub fn release(n: &mut Node) {
    let mut extras = n.extras_mut();
    match extras.perspective.as_deref_mut() {
        Some(rec) if rec.projection.is_some() => *rec = PerspectiveAttachment { projection: rec.projection, ..Default::default() },
        _ => extras.perspective = None,
    }
}

/// The message about `n` selected objects that an edit in perspective leaves as they are
/// ([`PerspectiveGrid::left_out`]); `None` when it leaves none.
pub fn left_out_message(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 selected object stays as it is: it reaches past the horizon of its perspective plane".into()),
        _ => Some(format!("{n} selected objects stay as they are: they reach past the horizon of their perspective planes")),
    }
}

/// An object reaches past the horizon of its plane, or its plane lies behind the viewer: it has no
/// bounds on the plane.
struct PastHorizon;

/// The bounds of `c` mapped by `hi`, halved up to `depth` times until every piece maps with its handles;
/// `None` when the curve reaches the horizon.
fn curve_bounds(c: CubicBez, hi: &Homography, depth: u32) -> Option<Rect> {
    let (a, b) = (hi.apply(c.p0)?, hi.apply(c.p3)?);
    if let (Some(p), Some(q)) = (hi.apply(c.p1), hi.apply(c.p2)) {
        return Some(CubicBez::new(a, p, q, b).bounding_box());
    }
    let depth = depth.checked_sub(1)?;
    let (first, second) = c.subdivide();
    Some(curve_bounds(first, hi, depth)?.union(curve_bounds(second, hi, depth)?))
}

/// The bounds of `n` mapped by `hi`: paths by their mapped curves, clip groups by their clipping path,
/// other objects by the corners that [`super::plane_corners`] gives them, which for an envelope are
/// those of its own shape. Where the projection of a symbol instance puts part of its art behind the
/// viewer, or `hi` maps part of it beyond the horizon, [`Node::geometric_bounds`] stands in for it,
/// also in a repeat.
/// When its shown objects and clipping paths have no box, its clip groups and layers are measured by
/// all of their members instead, so that it can still be moved. `None` when `n` has no geometry,
/// [`PastHorizon`] when part of it maps beyond the horizon. An Intertwine group is measured by its
/// members, and is beyond the horizon when a corner of its box is.
fn mapped_bounds(n: &Node, hi: &Homography, symbols: &SymbolBoxes) -> Result<Option<Rect>, PastHorizon> {
    let mut mapped = MappedBounds { hi, symbols, shown: true, by_handles: false, bounds: None };
    mapped.add(n).ok_or(PastHorizon)?;
    if mapped.bounds.is_none() {
        mapped.shown = false;
        mapped.add(n).ok_or(PastHorizon)?;
    }
    Ok(mapped.bounds)
}

/// The box [`mapped_bounds`] gathers. Each method returns `None` when part of what it adds maps
/// beyond the horizon.
struct MappedBounds<'a, 'd> {
    hi: &'a Homography,
    symbols: &'a SymbolBoxes<'d>,
    /// Whether groups and layers are measured by what they show, else by all of their members.
    shown: bool,
    /// Whether a path is beyond the horizon already when one of its direction handles is, else only
    /// when its curve is.
    by_handles: bool,
    bounds: Option<Rect>,
}

impl MappedBounds<'_, '_> {
    fn add(&mut self, n: &Node) -> Option<()> {
        if !self.shown
            && let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind
        {
            return children.iter().try_for_each(|c| self.add(c));
        }
        // The steps lie along a blend's own spine, which can reach past the key objects. Without one
        // they lie between the key objects, and with a single key object there are none.
        if let NodeKind::Blend { children, spec } = &n.kind
            && spec.spine.is_some()
            && !spec.no_spine
            && let Some(line) = vectorcraft_doc::live::blend_layout_line(children, spec)
        {
            self.add_path(&line)?;
        }
        // An Intertwine group is moved as a whole, so its box has to be in front of the viewer, the
        // corners without art included. The box on the plane is that of its members, or of those
        // corners when the handle of a member reaches out of the box and behind the viewer.
        if matches!(n.kind, NodeKind::Intertwine { .. }) {
            let mut whole = MappedBounds { bounds: None, ..*self };
            whole.add_whole(n)?;
            let mut members = MappedBounds { by_handles: true, bounds: None, ..*self };
            let measured = super::drawn_members(n).into_iter().flatten().try_for_each(|c| members.add(c));
            self.bounds = craft_geom::union_opt(self.bounds, measured.and(members.bounds).or(whole.bounds));
            return Some(());
        }
        if let Some(mut members) = super::drawn_members(n) {
            return members.try_for_each(|c| self.add(c));
        }
        match &n.kind {
            NodeKind::Path { path, .. } => self.add_path(path),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => n.clipping_path().map_or(Some(()), |clip| self.add_clip(clip)),
            _ => self.add_whole(n),
        }
    }

    /// Adds the box of `n` as an object that is moved as a whole: the one of [`super::plane_corners`],
    /// or when that reaches beyond the horizon, the box in which the symbol instances whose art does are
    /// measured as [`Node::geometric_bounds`] measures them, and last [`Node::geometric_bounds`].
    fn add_whole(&mut self, n: &Node) -> Option<()> {
        let (hi, symbols) = (self.hi, self.symbols);
        let drawn = || super::plane_corners(n, symbols);
        let before_horizon = || super::bounds_before_horizon(n, symbols, hi).map(super::rect_corners);
        let by_squares = || n.geometric_bounds().map(super::rect_corners);
        self.add_first(&[&drawn, &before_horizon, &by_squares])
    }

    /// Adds the first of `boxes`, which give the corners of the same object measured in different ways,
    /// that lies in front of the horizon. Adds nothing when none of them has corners.
    fn add_first(&mut self, boxes: &[&dyn Fn() -> Option<[Point; 4]>]) -> Option<()> {
        let mut any = false;
        for corners in boxes.iter().filter_map(|measure| measure()) {
            any = true;
            if self.add_corners(Some(corners)).is_some() {
                return Some(());
            }
        }
        (!any).then_some(())
    }

    /// The region clipping path `clip` clips to. A group that clips by its members' overlap adds the
    /// box that the mapped boxes of the shapes of all of them ([`Self::add_clip_shapes`]) and of
    /// [`Node::clip_box`] share. A member that reaches beyond the horizon does not count where the box
    /// of the overlap lies in front of it. A group or layer that holds such a group adds the region of
    /// each of its members.
    fn add_clip(&mut self, clip: &Arc<Node>) -> Option<()> {
        if let NodeKind::Group { clip: true, .. } = &clip.kind {
            return clip.clipping_path().map_or(Some(()), |c| self.add_clip(c));
        }
        if clip.clips_by_overlap() {
            let Some(overlap) = clip.clip_box(Some(self.symbols)) else { return Some(()) };
            let overlap = self.hi.map_rect_bbox(overlap);
            let mut shared = overlap;
            for c in clip.children().into_iter().flatten().filter(|c| c.visible) {
                let mut member = MappedBounds { bounds: None, ..*self };
                if member.add_clip(c).is_none() {
                    overlap?;
                    continue;
                }
                let Some(b) = member.bounds else { return Some(()) };
                let a = shared.unwrap_or(b);
                let (x0, y0) = (a.x0.max(b.x0), a.y0.max(b.y0));
                shared = Some(Rect::new(x0, y0, a.x1.min(b.x1).max(x0), a.y1.min(b.y1).max(y0)));
            }
            self.bounds = craft_geom::union_opt(self.bounds, shared);
            return Some(());
        }
        if clip.holds_clip_overlap() {
            return clip.clip_members().try_for_each(|c| self.add_clip(c));
        }
        self.add_clip_shapes(clip)
    }

    /// The union of the shapes `clip` clips by ([`Node::clip_shapes`]): its paths and compound paths
    /// by their mapped curves, type by the corners it is drawn at, images and placed documents by their
    /// frame, other objects by the corners of [`Node::clip_box`].
    fn add_clip_shapes(&mut self, clip: &Arc<Node>) -> Option<()> {
        if let NodeKind::Group { clip: true, .. } = &clip.kind {
            return clip.clipping_path().map_or(Some(()), |c| self.add_clip_shapes(c));
        }
        for c in clip.clip_objects() {
            match c.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::PlacedDocument(_) => {
                    self.add(c)?;
                }
                _ => self.add_corners(c.clip_box(Some(self.symbols)).map(super::rect_corners))?,
            }
        }
        Some(())
    }

    fn add_path(&mut self, path: &craft_geom::PathData) -> Option<()> {
        let mut mapped = path.clone();
        let mut whole = true;
        for a in mapped.subpaths.iter_mut().flat_map(|sp| sp.anchors.iter_mut()) {
            for q in [&mut a.p, &mut a.h_in, &mut a.h_out] {
                match self.hi.apply(*q) {
                    Some(v) => *q = v,
                    None => whole = false,
                }
            }
        }
        if whole {
            self.bounds = craft_geom::union_opt(self.bounds, mapped.bounds());
            return Some(());
        }
        if self.by_handles {
            return None;
        }
        // A direction handle can reach past the horizon while its curve stays before it.
        for sp in &path.subpaths {
            let points = sp.anchors.iter().map(|a| self.hi.apply(a.p).map(|p| Rect::from_points(p, p)));
            for b in points.chain((0..sp.segment_count()).map(|i| curve_bounds(sp.segment(i), self.hi, 16))) {
                self.bounds = craft_geom::union_opt(self.bounds, Some(b?));
            }
        }
        Some(())
    }

    /// Adds the box of `corners` as mapped, or nothing when one of them maps beyond the horizon.
    fn add_corners(&mut self, corners: Option<[Point; 4]>) -> Option<()> {
        let Some([p, q, r, s]) = corners.map(|corners| corners.map(|corner| self.hi.apply(corner))) else { return Some(()) };
        let mapped = Rect::from_points(p?, q?).union(Rect::from_points(r?, s?));
        self.bounds = craft_geom::union_opt(self.bounds, Some(mapped));
        Some(())
    }
}

/// Is `p` inside the convex quad `q` (either winding; a point on an edge is inside)?
pub(crate) fn in_quad(q: &[Point; 4], p: Point) -> bool {
    let mut sign = 0.0;
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let c = (b - a).cross(p - a);
        if c.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// Grid overlays (lines, horizon, vanishing points, widget) drawn whenever the grid is visible
/// (selecting a perspective tool shows it). `tol` = document units per screen pixel.
pub fn grid_overlays(doc: &Document, tol: f64) -> Vec<Overlay> {
    grid_overlays_in(doc, tol, Some(widget::WidgetPlace::default()))
}

/// [`grid_overlays`] with the Plane Switching Widget at `place` (None: hidden).
pub fn grid_overlays_in(doc: &Document, tol: f64, place: Option<widget::WidgetPlace>) -> Vec<Overlay> {
    let g = PerspectiveGrid::current(doc);
    if !g.visible {
        return vec![];
    }
    let mut out = vec![];
    for pl in g.shown_planes() {
        let (line, color) = (g.line_color(pl), g.plane_color(pl));
        for (a, b) in g.lines(pl) {
            out.push(Overlay::GridLine { a, b, color: line });
        }
        if pl == g.plane
            && let Some(h) = g.homography(pl)
        {
            let d = g.domain(pl);
            let corners: Vec<Point> =
                [(d.x0, d.y0), (d.x1, d.y0), (d.x1, d.y1), (d.x0, d.y1)].iter().filter_map(|&(x, y)| h.apply(Point::new(x, y))).collect();
            if corners.len() == 4 {
                out.push(Overlay::Path { path: crate::xform::polygon(&corners, true), color, width: 2.0, dashed: false });
            }
        }
    }
    let xs = [g.vp_left, g.vp_right, g.origin[0]];
    let (x0, x1) = (xs.iter().cloned().fold(f64::MAX, f64::min) - 50.0 * tol, xs.iter().cloned().fold(f64::MIN, f64::max) + 50.0 * tol);
    out.push(Overlay::Line { a: Point::new(x0, g.horizon), b: Point::new(x1, g.horizon), color: [0x60, 0x60, 0x60], dashed: true });
    if g.rulers {
        out.extend(g.ruler_overlays(tol));
    }
    // Widget.
    let Some(place) = place else { return out };
    let (faces, (c, r)) = g.widget_at(doc, tol, place);
    for (pl, q) in faces {
        let [cr, cg, cb] = pl.color();
        out.push(Overlay::Highlight { quad: q, color: [cr, cg, cb, if pl == g.plane { 230 } else { 70 }] });
        out.push(Overlay::Path { path: crate::xform::polygon(&q, true), color: [0x40, 0x40, 0x40], width: 1.0, dashed: false });
    }
    out.push(Overlay::Path {
        path: super::ellipse_path(c, r, r, 0.0),
        color: if g.plane == Plane::None { [0x20, 0x20, 0x20] } else { [0x99, 0x99, 0x99] },
        width: 1.5,
        dashed: false,
    });
    // The Hide Grid button: an X in a square, unlike the dot's ring.
    if let Some([a, b, c, d]) = g.hide_button_at(doc, tol, place) {
        out.push(Overlay::Highlight { quad: [a, b, c, d], color: [0xff, 0xff, 0xff, 200] });
        out.push(Overlay::Path { path: crate::xform::polygon(&[a, b, c, d], true), color: [0x40, 0x40, 0x40], width: 1.0, dashed: false });
        let inset = |p: Point, q: Point| p.lerp(q, 0.25);
        for (p, q) in [(a, c), (b, d)] {
            out.push(Overlay::Path {
                path: crate::xform::polygon(&[inset(p, q), inset(q, p)], false),
                color: [0x20, 0x20, 0x20],
                width: 1.5,
                dashed: false,
            });
        }
    }
    out.extend(plane_widget_overlays(&g, tol));
    out
}

// ---------- Perspective Grid tool ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    VpLeft,
    VpRight,
    VpVertical,
    Horizon,
    Origin,
    ExtentLeft,
    ExtentRight,
    Height,
    /// The left and right ground-level points: they move the whole grid.
    GroundLeft,
    GroundRight,
    /// The grid cell size widget, `n` cells up the line where the planes meet.
    Cell,
}

/// The ground-level points and the cell widget sit at least this far (screen pixels) from the
/// origin.
const NEAR_ORIGIN_PX: f64 = 24.0;

/// How many cells up the cell widget sits so it stays clear of the origin (`tol` = document units
/// per screen pixel).
fn cell_steps(g: &PerspectiveGrid, tol: f64) -> f64 {
    (NEAR_ORIGIN_PX * tol / g.cell.max(1e-9)).ceil().clamp(1.0, 1.0e6)
}

fn handles(g: &PerspectiveGrid, tol: f64) -> Vec<(Handle, Point)> {
    let o = Point::new(g.origin[0], g.origin[1]);
    let mut v = vec![(Handle::VpLeft, Point::new(g.vp_left, g.horizon))];
    if g.kind != 1 {
        v.push((Handle::VpRight, Point::new(g.vp_right, g.horizon)));
    }
    if g.kind == 3 {
        v.push((Handle::VpVertical, Point::new(g.vp_vertical[0], g.vp_vertical[1])));
    }
    v.push((Handle::Origin, o));
    let mut at = |h: Handle, pl: Plane, q: Point| {
        if let Some(p) = g.to_page(pl, q) {
            v.push((h, p));
        }
    };
    at(Handle::ExtentLeft, Plane::Left, Point::new(g.extent, 0.0));
    at(Handle::ExtentRight, Plane::Right, Point::new(g.right_extent(), 0.0));
    at(Handle::Height, Plane::Left, Point::new(0.0, g.height));
    at(Handle::Cell, Plane::Left, Point::new(0.0, g.cell * cell_steps(g, tol)));
    // The ground-level points: a little way from the origin along each wall's ground line.
    for (h, pl) in [(Handle::GroundLeft, Plane::Left), (Handle::GroundRight, Plane::Right)] {
        if let Some(p) = g.to_page(pl, Point::new(g.cell, 0.0)).filter(|p| p.distance(o) > 1e-9) {
            v.push((h, o + (p - o).normalize() * (NEAR_ORIGIN_PX * tol)));
        }
    }
    // The horizon handle sits on the horizon above the origin.
    v.push((Handle::Horizon, Point::new(g.origin[0], g.horizon)));
    v
}

/// A widget drag: the widget, the grid and the pointer when it was pressed, and the cell widget's
/// steps then.
struct Press {
    handle: Handle,
    grid: PerspectiveGrid,
    at: Point,
    steps: f64,
}

/// `g` moved by `d`: the whole grid, vanishing points and horizon too.
fn translated(g: &PerspectiveGrid, d: Vec2) -> PerspectiveGrid {
    let mut n = g.clone();
    n.origin = [g.origin[0] + d.x, g.origin[1] + d.y];
    n.horizon += d.y;
    n.vp_left += d.x;
    n.vp_right += d.x;
    n.vp_vertical = [g.vp_vertical[0] + d.x, g.vp_vertical[1] + d.y];
    n
}

/// The grid with a widget dragged to `p`. Shift constrains: a vanishing point keeps the horizon,
/// the ground-level points and the origin move along one axis, extents and the height go by whole
/// cells. Alt drags both extents together.
fn drag_handle(press: &Press, p: Point, mods: Mods) -> PerspectiveGrid {
    let g = &press.grid;
    let mut n = g.clone();
    let along_axis = |p: Point| {
        let d = p - press.at;
        if !mods.shift {
            d
        } else if d.x.abs() >= d.y.abs() {
            Vec2::new(d.x, 0.0)
        } else {
            Vec2::new(0.0, d.y)
        }
    };
    let cells = |v: f64| if mods.shift { (v / g.cell).round().max(1.0) * g.cell } else { v.max(g.cell) };
    let h = press.handle;
    match h {
        Handle::VpLeft | Handle::VpRight => {
            if !mods.shift {
                n.horizon = p.y;
            }
            match (h == Handle::VpLeft, g.lock_station && g.kind != 1) {
                (left, true) => n.swing(left, p.x),
                (true, false) => n.vp_left = p.x,
                (false, false) => n.vp_right = p.x,
            }
        }
        Handle::VpVertical => n.vp_vertical = [p.x, p.y],
        Handle::Horizon => n.horizon = p.y,
        Handle::Origin => {
            let d = along_axis(p);
            n.origin = [g.origin[0] + d.x, g.origin[1] + d.y];
        }
        Handle::GroundLeft | Handle::GroundRight => n = translated(g, along_axis(p)),
        Handle::ExtentLeft | Handle::ExtentRight => {
            let pl = if h == Handle::ExtentRight { Plane::Right } else { Plane::Left };
            if let Some(q) = g.to_plane(pl, p) {
                let e = cells(q.x);
                if h == Handle::ExtentLeft || mods.alt {
                    n.extent = e;
                }
                if h == Handle::ExtentRight || mods.alt {
                    n.extent_right = Some(e);
                }
            }
        }
        Handle::Height => {
            if let Some(q) = g.to_plane(Plane::Left, p) {
                n.height = cells(q.y);
            }
        }
        Handle::Cell => {
            if let Some(q) = g.to_plane(Plane::Left, p) {
                n.cell = (q.y / press.steps).max(0.5);
            }
        }
    }
    if n.validate().is_ok() { n } else { g.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    fn grid(kind: u8) -> PerspectiveGrid {
        PerspectiveGrid::preset(kind, Rect::new(0.0, 0.0, 800.0, 600.0))
    }

    #[test]
    fn homography_maps_plane_corners_to_the_vanishing_points() {
        for kind in [1u8, 2, 3] {
            let g = grid(kind);
            for pl in Plane::ALL {
                let h = g.homography(pl).unwrap();
                // The plane origin is the ground-level origin.
                let o = h.apply(Point::new(0.0, 0.0)).unwrap();
                assert!((o - Point::new(g.origin[0], g.origin[1])).hypot() < 1e-9, "{kind} {pl:?}");
                // Far along a receding axis, points approach the vanishing point on the horizon.
                let far = h.apply(Point::new(1e9, 0.0)).unwrap();
                let expect = match (kind, pl) {
                    (1, Plane::Left | Plane::Ground) => None,
                    (1, Plane::Right) => Some(Point::new(g.vp_left, g.horizon)),
                    (_, Plane::Left) => Some(Point::new(g.vp_left, g.horizon)),
                    _ => Some(Point::new(g.vp_right, g.horizon)),
                };
                if let Some(e) = expect {
                    assert!((far - e).hypot() < 1e-3, "{kind} {pl:?} {far:?}");
                }
            }
        }
        // 2-point walls: verticals stay vertical and unforeshortened at the origin edge.
        let g = grid(2);
        let top = g.to_page(Plane::Left, Point::new(0.0, 100.0)).unwrap();
        assert!((top - Point::new(g.origin[0], g.origin[1] - 100.0)).hypot() < 1e-9);
        // Foreshortening: u = distance lands halfway to the vanishing point.
        let mid = g.to_page(Plane::Right, Point::new(g.distance, 0.0)).unwrap();
        let want = Point::new(g.origin[0], g.origin[1]).lerp(Point::new(g.vp_right, g.horizon), 0.5);
        assert!((mid - want).hypot() < 1e-9);
    }

    #[test]
    fn homography_round_trips() {
        for kind in [1u8, 2, 3] {
            let g = grid(kind);
            for pl in Plane::ALL {
                for q in [Point::new(10.0, 20.0), Point::new(300.0, 5.0), Point::new(0.0, 0.0), Point::new(123.0, 77.0)] {
                    let p = g.to_page(pl, q).unwrap();
                    let back = g.to_plane(pl, p).unwrap();
                    assert!((back - q).hypot() < 1e-6, "{kind} {pl:?} {q:?} → {back:?}");
                }
            }
        }
        assert!(grid(2).homography(Plane::None).is_none());
    }

    #[test]
    fn attach_map_keeps_the_dragged_corners() {
        let g = grid(2);
        let b = Rect::new(450.0, 300.0, 550.0, 420.0);
        let m = g.attach_map(Plane::Right, b).unwrap();
        assert!((m(Point::new(b.x0, b.y0)).unwrap() - Point::new(b.x0, b.y0)).hypot() < 1e-6);
        assert!((m(Point::new(b.x1, b.y1)).unwrap() - Point::new(b.x1, b.y1)).hypot() < 1e-6);
        // The other corners lie on grid lines through the plane: the top-right corner is on the
        // line from the top-left corner to the right vanishing point.
        let tr = m(Point::new(b.x1, b.y0)).unwrap();
        let vp = Point::new(g.vp_right, g.horizon);
        assert!((tr - Point::new(b.x0, b.y0)).cross(vp - Point::new(b.x0, b.y0)).abs() < 1e-6);
        assert!(tr.y != b.y0);
    }

    /// The map for a line or an arc keeps both ends of a slanted run on a wall whose axis runs left
    /// and on one whose axis runs right, and turns the axes it was drawn along as far from the
    /// plane's horizontal, the same way as seen on the page.
    #[test]
    fn attach_ends_homography_keeps_both_ends_and_turns_the_axes_alike() {
        let g = grid(2);
        for (pl, p) in [(Plane::Left, Point::new(300.0, 420.0)), (Plane::Right, Point::new(500.0, 420.0))] {
            for rotation in [0.0_f64, 1.0, -30.0] {
                let q = p + Vec2::new(40.0, -40.0);
                let h = g.attach_ends_homography(pl, [p, q], DrawnRun::Arc { rotation }, false).unwrap();
                let (hp, hq) = (h.apply(p).unwrap(), h.apply(q).unwrap());
                assert!((hp - p).hypot() < 1e-6 && (hq - q).hypot() < 1e-6, "{pl:?} {rotation}: {hp:?} {hq:?}");
                // A point along the turned horizontal the art was drawn along.
                let (sin, cos) = rotation.to_radians().sin_cos();
                let along = h.apply(p + Vec2::new(cos, sin) * 10.0).unwrap();
                let flat = |z: Point| g.to_plane(pl, z).unwrap();
                let d = flat(along) - flat(p);
                assert!((d.y.abs().atan2(d.x.abs()).to_degrees() - rotation.abs()).abs() < 1e-6, "{pl:?} {rotation}: {d:?}");
                if rotation != 0.0 {
                    let level = g.to_page(pl, flat(p) + Vec2::new(d.x, 0.0)).unwrap();
                    assert!((level - p).cross(along - p) * rotation > 0.0, "{pl:?} {rotation}: turned the other way");
                }
            }
        }
        // An arc along one of its axes keeps its ends as well, a level one too, and is not mirrored.
        let p = Point::new(300.0, 420.0);
        let arc = |rotation| DrawnRun::Arc { rotation };
        for (d, rotation) in
            [(Vec2::new(40.0, 40.0), 45.0), (Vec2::new(40.0, 40.0), -45.0), (Vec2::new(40.0, -40.0), 45.0), (Vec2::new(40.0, 0.0), 0.0)]
        {
            let q = p + d;
            let h = g.attach_ends_homography(Plane::Left, [p, q], arc(rotation), false).unwrap();
            let (hp, hq) = (h.apply(p).unwrap(), h.apply(q).unwrap());
            assert!((hp - p).hypot() < 1e-6 && (hq - q).hypot() < 1e-6, "{d:?} {rotation}: {hp:?} {hq:?}");
            assert!(h.affine_at(p).unwrap().determinant() > 0.0, "{d:?} {rotation}: mirrored");
        }
        let one_point = g.attach_ends_homography(Plane::Left, [p, p], arc(0.0), false);
        assert!(one_point.is_none(), "one point has no direction");
    }

    /// Snapping the ends of an arc one by one can put them along one of its turned axes, which would
    /// flatten it. Such an arc moves whole onto the gridlines and keeps its size along both axes;
    /// one that keeps its curve when its ends snap lands with both on gridlines.
    #[test]
    fn a_turned_arc_is_not_flattened_by_snapping() {
        let g = grid(2);
        let ends = |a: (f64, f64), c: (f64, f64)| {
            let [p, q] = [a, c].map(|(u, v)| g.to_page(Plane::Left, Point::new(u * g.cell, v * g.cell)).unwrap());
            let h = g.attach_ends_homography(Plane::Left, [p, q], DrawnRun::Arc { rotation: 45.0 }, true).unwrap();
            [p, q].map(|z| g.to_plane(Plane::Left, h.apply(z).unwrap()).unwrap().to_vec2() / g.cell)
        };
        let near = |a: Vec2, u: f64, v: f64| (a - Vec2::new(u, v)).hypot() < 1e-6;
        // One by one these would snap to (7, 5) and (6.6, 5.4), along a 45° axis.
        let [a, c] = ends((7.18, 5.1), (6.78, 5.4));
        assert!(near(a, 7.0, 5.0) && near(c, 6.6, 5.3), "{a:?} {c:?}");
        let [a, c] = ends((7.18, 5.1), (6.78, 5.36));
        assert!(near(a, 7.0, 5.0) && near(c, 6.6, 5.26), "{a:?} {c:?}");
        let [a, c] = ends((7.1, 5.1), (4.9, 9.1));
        assert!(near(a, 7.0, 5.0) && near(c, 5.0, 9.0), "{a:?} {c:?}");
    }

    /// The map for a line keeps both ends of a slanted one, and puts a level or upright one along
    /// the plane's axis from its first end, without mirroring it on any plane.
    #[test]
    fn attach_ends_homography_puts_a_level_line_along_the_plane() {
        let g = grid(2);
        for (pl, p) in [(Plane::Left, Point::new(300.0, 420.0)), (Plane::Right, Point::new(500.0, 420.0)), (Plane::Ground, Point::new(400.0, 500.0))]
        {
            for d in [Vec2::new(40.0, -30.0), Vec2::new(40.0, 0.0), Vec2::new(0.0, -30.0)] {
                let q = p + d;
                let h = g.attach_ends_homography(pl, [p, q], DrawnRun::Line, false).unwrap();
                let (hp, hq) = (h.apply(p).unwrap(), h.apply(q).unwrap());
                assert!((hp - p).hypot() < 1e-6, "{pl:?} {d:?}: starts at {hp:?}");
                let run = g.to_plane(pl, hq).unwrap() - g.to_plane(pl, p).unwrap();
                if d.y == 0.0 {
                    assert!(run.y.abs() < 1e-6 && run.x.abs() > 1.0, "{pl:?} {d:?}: {run:?}");
                } else if d.x == 0.0 {
                    assert!(run.x.abs() < 1e-6 && run.y.abs() > 1.0, "{pl:?} {d:?}: {run:?}");
                } else {
                    assert!((hq - q).hypot() < 1e-6, "{pl:?} {d:?}: ends at {hq:?}");
                }
                assert!(h.affine_at(p).unwrap().determinant() > 0.0, "{pl:?} {d:?}: mirrored");
            }
        }
        // Below the right vanishing point, alignment would collapse the line. Below the left one,
        // the line already follows its axis.
        for x in [g.vp_left, g.vp_right] {
            let (p, q) = (Point::new(x, 500.0), Point::new(x, 450.0));
            let h = g.attach_ends_homography(Plane::Ground, [p, q], DrawnRun::Line, false).unwrap();
            let (hp, hq) = (h.apply(p).unwrap(), h.apply(q).unwrap());
            assert!((hp - p).hypot() < 1e-6 && (hq - q).hypot() < 1e-6, "at {x}: {hp:?} to {hq:?}");
        }
        let (p, q) = (Point::new(790.0, 480.0), Point::new(790.0, 253.0));
        let h = g.attach_ends_homography(Plane::Ground, [p, q], DrawnRun::Line, false).unwrap();
        let (hp, hq) = (h.apply(p).unwrap(), h.apply(q).unwrap());
        assert!((hp - p).hypot() < 1e-6 && (hq - q).hypot() < 1e-6, "{hp:?} to {hq:?}");
        let beyond = [Point::new(400.0, 500.0), Point::new(300.0, 100.0)];
        assert!(g.attach_ends_homography(Plane::Ground, beyond, DrawnRun::Line, false).is_none(), "beyond the horizon");
    }

    #[test]
    fn keep_shape_homography_keeps_the_top_left_corner_and_one_scale() {
        let g = grid(2);
        for pl in [Plane::Left, Plane::Right, Plane::Ground] {
            let d = g.domain(pl);
            let tl = g.to_page(pl, Point::new(d.x0 + d.width() * 0.3, d.y0 + d.height() * 0.4)).unwrap();
            let hi = g.homography(pl).unwrap().inverse().unwrap();
            // Wide, tall, and a box with no size, which keeps plane units.
            for (w, h) in [(200.0, 30.0), (30.0, 200.0), (0.0, 0.0)] {
                let m = g.keep_shape_homography(pl, Rect::new(tl.x, tl.y, tl.x + w, tl.y + h)).unwrap();
                assert!((m.apply(tl).unwrap() - tl).hypot() < 1e-6, "{pl:?} {w}×{h}: the corner stays");
                let q = |v: Vec2| hi.apply(m.apply(tl + v).unwrap()).unwrap() - hi.apply(tl).unwrap();
                let (right, down) = (q(Vec2::new(1.0, 0.0)), q(Vec2::new(0.0, 1.0)));
                assert!(right.y.abs() < 1e-9 && down.x.abs() < 1e-9, "{pl:?} {w}×{h}: axis-aligned on the plane: {right:?} {down:?}");
                assert!((right.x.abs() - down.y.abs()).abs() < 1e-9, "{pl:?} {w}×{h}: one scale: {right:?} {down:?}");
                // The longer side spans on the plane what it spanned between the box's corners
                // before; a box with no size keeps plane units.
                let (a, c) = (hi.apply(tl).unwrap(), hi.apply(tl + Vec2::new(w, h)).unwrap());
                if w == 0.0 {
                    assert!((right.x.abs() - 1.0).abs() < 1e-9, "{pl:?}: plane units: {right:?}");
                } else if w >= h {
                    assert!((q(Vec2::new(w, 0.0)).x.abs() - (c.x - a.x).abs()).abs() < 1e-6, "{pl:?} {w}×{h}: width on the plane");
                } else {
                    assert!((q(Vec2::new(0.0, h)).y.abs() - (c.y - a.y).abs()).abs() < 1e-6, "{pl:?} {w}×{h}: height on the plane");
                }
                // Right and down on the page stay right and down at the corner.
                assert!(m.apply(tl + Vec2::new(1.0, 0.0)).unwrap().x > tl.x, "{pl:?} {w}×{h}: right stays right");
                assert!(m.apply(tl + Vec2::new(0.0, 1.0)).unwrap().y > tl.y, "{pl:?} {w}×{h}: down stays down");
            }
        }
    }

    #[test]
    fn keep_shape_homography_uses_the_other_axis_when_the_longer_sides_extent_collapses() {
        for wide in [false, true] {
            let mut g = grid(if wide { 3 } else { 2 });
            let vanishing = if wide {
                g.vp_vertical = [-2000.0, -300.0];
                Point::new(g.vp_vertical[0], g.vp_vertical[1])
            } else {
                g.horizon = -300.0;
                Point::new(g.vp_left, g.horizon)
            };
            let toward_origin = Point::new(g.origin[0], g.origin[1]) - vanishing;
            let (a, b) = if wide { (0.9, 0.98) } else { (0.6, 0.8) };
            let bounds = Rect::from_points(vanishing + toward_origin * a, vanishing + toward_origin * b);
            assert_eq!(bounds.width() >= bounds.height(), wide);
            let hi = g.homography(Plane::Left).unwrap().inverse().unwrap();
            let first = Point::new(bounds.x0, bounds.y0);
            let last = Point::new(bounds.x1, bounds.y1);
            let delta = hi.apply(last).unwrap() - hi.apply(first).unwrap();
            assert!((if wide { delta.x } else { delta.y }).abs() < 1e-9);
            let map = g.keep_shape_homography(Plane::Left, bounds).expect("a visible rectangle has a nonzero plane extent");
            assert!(map.apply(first).unwrap().distance(first) < 1e-9);
            let q = hi.apply(map.apply(first).unwrap()).unwrap();
            let right = hi.apply(map.apply(first + Vec2::new(1.0, 0.0)).unwrap()).unwrap() - q;
            let down = hi.apply(map.apply(first + Vec2::new(0.0, 1.0)).unwrap()).unwrap() - q;
            assert!(right.x.abs() > 1e-12 && down.y.abs() > 1e-12);
            assert!((right.x.abs() - down.y.abs()).abs() < 1e-9);
        }
    }

    #[test]
    fn move_map_slides_within_the_plane() {
        let g = grid(2);
        let from = g.to_page(Plane::Left, Point::new(50.0, 50.0)).unwrap();
        let to = g.to_page(Plane::Left, Point::new(80.0, 60.0)).unwrap();
        let m = g.move_map(Plane::Left, from, to).unwrap();
        let p = g.to_page(Plane::Left, Point::new(10.0, 10.0)).unwrap();
        let q = g.to_plane(Plane::Left, m(p).unwrap()).unwrap();
        assert!((q - Point::new(40.0, 20.0)).hypot() < 1e-6);
    }

    #[test]
    fn grid_serde_and_merge() {
        let g = grid(3);
        let mut d = Document::new(800.0, 600.0);
        g.store(&mut d);
        assert_eq!(PerspectiveGrid::from_doc(&d), Some(g.clone()));
        let m = g.merged(&json!({"kind": 1, "cell": 25})).unwrap();
        assert_eq!((m.kind, m.cell), (1, 25.0));
        assert!(g.merged(&json!({"distance": -1})).is_err());
    }

    #[test]
    fn grid_tool_widget_and_handles() {
        let mut d = Document::new(800.0, 600.0);
        grid(2).store(&mut d);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let g = PerspectiveGrid::effective(&d);
        let mut t = PerspectiveGridTool::default();
        // The horizon handle drags up and down; in a view turned 90° it drags left and right on
        // screen.
        let horizon = handles(&g, c.tol(1.0)).into_iter().find(|h| h.0 == Handle::Horizon).map(|h| h.1).unwrap();
        assert_eq!(t.cursor(&c, horizon, Mods::default()), Cursor::ResizeV);
        let mut turned = cx(&d, &s, &p);
        turned.screen = turned_view(90.0);
        assert_eq!(t.cursor(&turned, horizon, Mods::default()), Cursor::ResizeH);
        // Click the right face of the widget.
        let (faces, _) = g.widget(&d, 1.0);
        let q = faces[1].1;
        let centre = Point::new((q[0].x + q[1].x + q[2].x + q[3].x) / 4.0, (q[0].y + q[1].y + q[2].y + q[3].y) / 4.0);
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, centre.x, centre.y)),
            vec![Action::Exec("perspective.plane.set".into(), json!({"plane": "right"}))]
        );
        // Drag the left vanishing point.
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, g.vp_left, g.horizon));
        assert_eq!(acts, vec![Action::Begin("Edit Perspective Grid".into())]);
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, g.vp_left - 40.0, g.horizon + 10.0));
        let Action::Preview(cmd, v) = &acts[0] else { panic!() };
        assert_eq!(cmd, "perspective.grid.set");
        assert_eq!(v["vpLeft"], json!(g.vp_left - 40.0));
        assert_eq!(v["horizon"], json!(g.horizon + 10.0));
        assert_eq!((&v["visible"], v.get("plane")), (&json!(true), None), "the active plane is not the handle's to set");
        assert!(!grid_overlays(&d, 1.0).is_empty());
    }

    /// A release where the last move was, with its keys, only commits the drag. One with another
    /// Alt previews the drag again first, and one after no move at all is a click.
    #[test]
    fn a_release_previews_a_plane_drag_again_only_when_it_differs_from_the_last_move() {
        let mut d = Document::new(800.0, 600.0);
        grid(2).store(&mut d);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let (_, w) = PerspectiveGrid::effective(&d).plane_widgets().into_iter().find(|(pl, _)| *pl == Plane::Right).unwrap();
        let to = w + Vec2::new(-12.0, 0.0);
        let alt = Mods { alt: true, ..Default::default() };
        let tools: [Box<dyn Tool>; 2] = [Box::new(PerspectiveGridTool::default()), Box::new(PerspectiveSelectionTool::default())];
        for mut t in tools {
            let mut send = |kind, at: Point, mods| t.pointer(&c, &PointerEvent::new(kind, at.x, at.y).with_mods(mods));
            send(PointerKind::Down, w, Mods::default());
            send(PointerKind::Drag, to, Mods::default());
            assert_eq!(send(PointerKind::Up, to, Mods::default()), vec![Action::Commit]);

            send(PointerKind::Down, w, Mods::default());
            send(PointerKind::Drag, to, Mods::default());
            let acts = send(PointerKind::Up, to, alt);
            let [Action::Preview(cmd, v), Action::Commit] = acts.as_slice() else { panic!("{acts:?}") };
            assert_eq!((cmd.as_str(), &v["objects"]), ("perspective.plane.move", &json!("copy")));

            // The next press starts afresh: its release elsewhere, with no move before it, moves nothing.
            send(PointerKind::Down, w, Mods::default());
            assert_eq!(send(PointerKind::Up, to, Mods::default()), vec![Action::Commit]);
        }
    }

    #[test]
    fn the_hide_grid_button_hides_the_grid_and_the_dot_only_clears_the_plane() {
        let mut d = Document::new(800.0, 600.0);
        grid(2).store(&mut d);
        let (s, p) = (Selection::default(), paint());
        let g = PerspectiveGrid::effective(&d);
        assert!(g.visible);
        let centre = |q: &[Point; 4]| Point::new(q.iter().map(|p| p.x).sum::<f64>() / 4.0, q.iter().map(|p| p.y).sum::<f64>() / 4.0);
        let hide = vec![Action::Exec("perspective.grid.show".into(), json!({"visible": false}))];
        let clear = vec![Action::Exec("perspective.plane.set".into(), json!({"plane": "none"}))];
        for zoom in [0.5, 1.0, 4.0] {
            let screen = crate::ScreenFrame {
                origin: Point::new(-120.0, 35.0),
                right: Vec2::new(1.0 / zoom, 0.0),
                down: Vec2::new(0.0, 1.0 / zoom),
                size: (900.0, 640.0),
                bars: (18.0, 18.0),
            };
            for corner in widget::WidgetCorner::ALL {
                let mut c = cx(&d, &s, &p);
                c.zoom = zoom;
                c.screen = Some(screen);
                c.plane_widget = Some(corner);
                let place = widget::WidgetPlace { screen: Some(&screen), corner };
                let x = centre(&g.hide_button_at(&d, c.tol(1.0), place).unwrap());
                let (faces, (dot, dot_r)) = g.widget_at(&d, c.tol(1.0), place);
                // The button is clear of the cube's faces and the dot.
                assert!(faces.iter().all(|(_, q)| !in_quad(q, x)), "{zoom} {corner:?}");
                assert!(x.distance(dot) > 20.0 / zoom, "{zoom} {corner:?}");
                let what = format!("{zoom} {corner:?}");
                // Its click area is 24 screen pixels across, inside the window clear of the scroll
                // bars, and touches neither
                // a face nor the dot's click area; a click near its edge, outside the drawn square,
                // still hides.
                let hit = g.hide_button_hit_at(&d, c.tol(1.0), place).unwrap();
                assert!((hit[0].distance(hit[1]) * zoom - 24.0).abs() < 1e-6, "{what}");
                let near = hit.map(|q| q.lerp(x, 1.0 / 24.0));
                for q in near {
                    assert!(faces.iter().all(|(_, f)| !in_quad(f, q)), "{what}");
                    assert!(q.distance(dot) > dot_r * 1.5, "{what}");
                    let s = Point::new((q.x - screen.origin.x) * zoom, (q.y - screen.origin.y) * zoom);
                    let (w, h) = screen.clear_size();
                    assert!(s.x > 0.0 && s.y > 0.0 && s.x < w && s.y < h, "{what}: {s:?}");
                    assert_eq!(PerspectiveGridTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, q.x, q.y)), hide, "{what}");
                }
                assert_eq!(PerspectiveGridTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, x.x, x.y)), hide, "{what}");
                assert_eq!(PerspectiveSelectionTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, x.x, x.y)), hide, "{what}");
                assert_eq!(PerspectiveGridTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, dot.x, dot.y)), clear, "{what}");
                assert_eq!(PerspectiveSelectionTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, dot.x, dot.y)), clear, "{what}");
            }
        }
        // On a hidden grid, the Perspective Grid tool's press there shows the grid again.
        let mut hidden = d.clone();
        let mut h = g.clone();
        h.visible = false;
        h.store(&mut hidden);
        let c = cx(&hidden, &s, &p);
        let x = centre(&h.hide_button_at(&hidden, c.tol(1.0), widget::WidgetPlace::default()).unwrap());
        let acts = PerspectiveGridTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, x.x, x.y));
        assert_eq!(acts.first(), Some(&Action::Exec("perspective.grid.show".into(), json!({"visible": true}))), "{acts:?}");
        assert!(!acts.contains(&hide[0]), "{acts:?}");
    }

    #[test]
    fn the_hide_grid_button_needs_room_in_the_window() {
        let mut d = Document::new(800.0, 600.0);
        grid(2).store(&mut d);
        let (s, p) = (Selection::default(), paint());
        let g = PerspectiveGrid::effective(&d);
        let hide = Action::Exec("perspective.grid.show".into(), json!({"visible": false}));
        // A window too narrow for the button's click area has no button: nothing draws it and a
        // press where part of it would be does not hide the grid.
        let narrow = crate::ScreenFrame {
            origin: Point::new(0.0, 0.0),
            right: Vec2::new(1.0, 0.0),
            down: Vec2::new(0.0, 1.0),
            size: (68.0, 640.0),
            bars: (0.0, 0.0),
        };
        for corner in widget::WidgetCorner::ALL {
            let mut c = cx(&d, &s, &p);
            c.screen = Some(narrow);
            c.plane_widget = Some(corner);
            let place = widget::WidgetPlace { screen: Some(&narrow), corner };
            assert_eq!(g.hide_button_at(&d, c.tol(1.0), place), None, "{corner:?}");
            assert_eq!(g.hide_button_hit_at(&d, c.tol(1.0), place), None, "{corner:?}");
            let y = if matches!(corner, widget::WidgetCorner::BottomLeft | widget::WidgetCorner::BottomRight) { 600.0 } else { 40.0 };
            for x in [66.0, 67.0] {
                let x = if matches!(corner, widget::WidgetCorner::TopRight | widget::WidgetCorner::BottomRight) { 68.0 - x } else { x };
                let acts = PerspectiveGridTool::default().pointer(&c, &PointerEvent::new(PointerKind::Down, x, y));
                assert!(!acts.contains(&hide), "{corner:?} {x}: {acts:?}");
            }
            let overlays = grid_overlays_in(&d, c.tol(1.0), Some(place));
            assert!(!overlays.iter().any(|o| matches!(o, Overlay::Highlight { color: [0xff, 0xff, 0xff, 200], .. })), "{corner:?}");
        }
        // On the left the click area reaches 88 pixels: an 89-pixel window holds it, an 87-pixel
        // one doesn't, and neither does a 100-pixel one whose vertical scroll bar takes 13.
        let fits = crate::ScreenFrame { size: (89.0, 640.0), ..narrow };
        let short = crate::ScreenFrame { size: (100.0, 640.0), bars: (13.0, 0.0), ..narrow };
        let shorter = crate::ScreenFrame { size: (87.0, 640.0), ..narrow };
        assert_eq!(g.hide_button_hit_at(&d, 1.0, widget::WidgetPlace { screen: Some(&shorter), corner: widget::WidgetCorner::TopLeft }), None);
        for corner in [widget::WidgetCorner::TopLeft, widget::WidgetCorner::BottomLeft] {
            assert!(g.hide_button_hit_at(&d, 1.0, widget::WidgetPlace { screen: Some(&fits), corner }).is_some(), "{corner:?}");
            assert_eq!(g.hide_button_hit_at(&d, 1.0, widget::WidgetPlace { screen: Some(&short), corner }), None, "{corner:?}");
        }
        // In the bottom-right corner the widget and its button sit inside the scroll bars.
        let wide = crate::ScreenFrame { size: (600.0, 400.0), ..narrow };
        let barred = crate::ScreenFrame { bars: (13.0, 17.0), ..wide };
        let at = |f: &crate::ScreenFrame| {
            let place = widget::WidgetPlace { screen: Some(f), corner: widget::WidgetCorner::BottomRight };
            (g.widget_at(&d, 1.0, place).1.0, g.hide_button_at(&d, 1.0, place).unwrap()[0])
        };
        let ((dot, x), (dot_b, x_b)) = (at(&wide), at(&barred));
        assert!(dot_b.distance(Point::new(dot.x - 13.0, dot.y - 17.0)) < 1e-9, "{dot:?} {dot_b:?}");
        assert!(x_b.distance(Point::new(x.x - 13.0, x.y - 17.0)) < 1e-9, "{x:?} {x_b:?}");
        // Headless, nothing clips a press to the artboard, so a small one keeps the button.
        let mut small = Document::new(80.0, 80.0);
        grid(2).store(&mut small);
        assert!(PerspectiveGrid::effective(&small).hide_button_hit_at(&small, 1.0, widget::WidgetPlace::default()).is_some());
    }

    #[test]
    fn escape_cancels_a_grid_tool_drag() {
        let mut d = Document::new(800.0, 600.0);
        grid(2).store(&mut d);
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let g = PerspectiveGrid::effective(&d);
        let mut t = PerspectiveGridTool::default();
        assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty(), "no drag: Escape is the shortcut's");
        let widget = g.plane_widgets()[0].1;
        for (what, at, begin) in [("handle", Point::new(g.vp_left, g.horizon), "Edit Perspective Grid"), ("plane", widget, "Move Plane")] {
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)), vec![Action::Begin(begin.into())], "{what}");
            assert!(!t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x - 40.0, at.y + 10.0)).is_empty(), "{what}");
            assert!(t.key(&c, ToolKey::Enter, Mods::default()).is_empty(), "{what}: Enter leaves the drag alone");
            assert!(t.busy(), "{what}");
            assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}");
            assert!(!t.busy(), "{what}");
            // The rest of the drag does nothing.
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x - 60.0, at.y)).is_empty(), "{what}");
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x - 60.0, at.y)).is_empty(), "{what}");
        }
    }

    #[test]
    fn depth_moves_along_the_plane_normal() {
        // A grid with a viewing angle foreshortens each axis by its own distance.
        let angled = PerspectiveGrid { angle: Some(30.0), ..grid(3) };
        assert_ne!(angled.foreshortening().0, angled.foreshortening().1);
        for g in [grid(1), grid(2), grid(3), angled] {
            let kind = g.kind;
            for pl in Plane::ALL {
                let q = Point::new(40.0, 30.0);
                let from = g.homography_at(pl, 0.0).unwrap().apply(q).unwrap();
                let to = g.homography_at(pl, 25.0).unwrap().apply(q).unwrap();
                let d = g.depth_at(pl, 0.0, from, to).unwrap();
                assert!((d - 25.0).abs() < 1e-6, "{kind} {pl:?} {d}");
                // The map to the parallel plane keeps plane coordinates.
                let m = g.transform_map(pl, 0.0, Affine::IDENTITY, 25.0).unwrap();
                assert!((m.apply(from).unwrap() - to).hypot() < 1e-6);
                // In-plane: a plane-space translation.
                let m = g.transform_map(pl, 25.0, Affine::translate((10.0, -5.0)), 0.0).unwrap();
                let moved = g.homography_at(pl, 25.0).unwrap().inverse().unwrap().apply(m.apply(to).unwrap()).unwrap();
                assert!((moved - Point::new(50.0, 25.0)).hypot() < 1e-6, "{kind} {pl:?} {moved:?}");
            }
        }
        // Behind the viewer there is no plane.
        assert!(grid(2).homography_at(Plane::Left, -1.0e9).is_none());
    }

    /// A document without a grid has the default one. Any stored value that is not a grid is one that can't
    /// be read, `null` included.
    #[test]
    fn a_stored_value_that_is_not_a_grid_cannot_be_read() {
        let mut d = Document::new(800.0, 600.0);
        assert_eq!(PerspectiveGrid::unreadable(&d), None);
        assert_eq!(PerspectiveGrid::readable(&d).unwrap().kind, 2);
        let with = |key: &str, value: Value| {
            let mut stored = serde_json::to_value(grid(2)).unwrap();
            stored[key] = value;
            stored
        };
        for value in [Value::Null, json!({}), json!([1, 2]), with("kind", json!(4)), with("inferred", json!("corner"))] {
            d.unknown.insert(DOC_KEY.into(), value.clone());
            assert!(!PerspectiveGrid::end_positioning(&mut d));
            assert_eq!(d.unknown[DOC_KEY], value);
            let cause = PerspectiveGrid::unreadable(&d).unwrap_or_else(|| panic!("{value} was read"));
            assert_eq!(PerspectiveGrid::readable(&d), Err(cause));
        }
        grid(3).store(&mut d);
        assert_eq!(PerspectiveGrid::unreadable(&d), None);
        assert_eq!(PerspectiveGrid::readable(&d).unwrap().kind, 3);
    }

    #[test]
    fn attachments_live_on_objects_and_legacy_ones_are_adopted() {
        let (mut d, id) = doc_with_rect();
        let mut g = grid(2);
        g.attached.insert(id.0.to_string(), Plane::Right);
        g.attached.insert("999999".into(), Plane::Left);
        // A grid as files from before stored it: the attachments in the grid.
        d.unknown.insert(DOC_KEY.into(), serde_json::to_value(&g).unwrap());
        let read = PerspectiveGrid::from_doc(&d).unwrap();
        assert_eq!(read.attachment_of(&d, id), Some((Plane::Right, 0.0)));
        read.store(&mut d);
        assert!(d.unknown[DOC_KEY].get("attached").is_none(), "the stored grid keeps none");
        assert_eq!(attachment(d.node(id).unwrap()), Some((Plane::Right, 0.0)));
        assert_eq!(PerspectiveGrid::from_doc(&d).unwrap().attached_plane(id), Some(Plane::Right));
        // Released since: not adopted.
        let (mut d2, id2) = doc_with_rect();
        let mut old = grid(2);
        old.attached.insert(id2.0.to_string(), Plane::Left);
        d2.unknown.insert(DOC_KEY.into(), serde_json::to_value(&old).unwrap());
        grid(2).store(&mut d2);
        assert!(d2.node(id2).unwrap().extras().perspective.is_none());
    }

    /// The perspective box of a symbol instance is the box of its art, as for a path that lies
    /// there, also when the instance is turned.
    #[test]
    fn plane_bounds_measure_a_symbol_instance_by_its_art() {
        let (mut d, path) = doc_with_rect();
        let layer = d.layers[0].id;
        // The art is 50 pt square with its corner at (300, 20).
        let art =
            Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(300.0, 20.0, 350.0, 70.0)), vectorcraft_doc::Appearance::default_art());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: std::sync::Arc::new(art) });
        // Both put the art at (100, 100)–(200, 200), where the path is.
        let flat = Affine::new([2.0, 0.0, 0.0, 2.0, -500.0, 60.0]);
        let turned = Affine::new([0.0, 2.0, -2.0, 0.0, 240.0, -500.0]);
        grid(2).store(&mut d);
        set_attachment(d.node_mut(path).unwrap(), Plane::Left, 0.0);
        let g = PerspectiveGrid::current(&d);
        let want = g.plane_bounds(&d, &[path]).unwrap().2;
        for xf in [flat, turned] {
            let id = d.alloc_id();
            let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf });
            set_attachment(&mut n, Plane::Left, 0.0);
            d.insert(Some(layer), 0, n).unwrap();
            let got = g.plane_bounds(&d, &[id]).unwrap().2;
            for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                assert!((a - b).abs() < 1e-6, "{xf:?}: {got:?}, not {want:?}");
            }
        }
    }

    /// The perspective box and the check for objects past the horizon measure a symbol's art once, until
    /// the art changes.
    #[test]
    fn the_perspective_box_keeps_the_measurements_of_symbol_art() {
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
        let (mut d, path) = doc_with_rect();
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let square = |side: f64| {
            let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            std::sync::Arc::new(Node::path(NodeId(900), shape, vectorcraft_doc::Appearance::default_art()))
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: square(50.0) });
        d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((100.0, 100.0)) })).unwrap();
        grid(2).store(&mut d);
        for id in [path, id] {
            set_attachment(d.node_mut(id).unwrap(), Plane::Left, 0.0);
        }
        let g = PerspectiveGrid::current(&d);
        let measured = |d: &Document| {
            let before = vectorcraft_doc::art_boxes_measured();
            let (_, _, b) = g.plane_bounds(d, &[id]).unwrap();
            assert!(g.left_out(d, &[path, id]).is_empty(), "both are before the horizon");
            (b, vectorcraft_doc::art_boxes_measured() - before)
        };
        let (small, first) = measured(&d);
        assert_eq!(first, 1, "the first box measures the art, and the check after it does not");
        assert_eq!(measured(&d), (small, 0));
        d.symbols[0].art = square(80.0);
        let (large, changed) = measured(&d);
        assert_eq!(changed, 1, "changed art is measured again");
        assert!(large.width() > small.width() && large.height() > small.height(), "{large:?} holds the larger art, unlike {small:?}");
    }

    /// The perspective box of an envelope is that of its surface, whatever size its content has, and a
    /// clip group's is that of its clipping path. Both are the box of a path that lies where they draw.
    #[test]
    fn plane_bounds_measure_what_an_envelope_and_a_clip_group_draw() {
        let (mut d, path) = doc_with_rect();
        let layer = d.layers[0].id;
        let place = Rect::new(100.0, 100.0, 200.0, 200.0);
        let boxed = |d: &mut Document, r: Rect| {
            Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art()))
        };
        let large = Rect::new(60.0, 60.0, 300.0, 300.0);
        let points = vec![Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(100.0, 200.0), Point::new(200.0, 200.0)];
        let envelope = NodeKind::Envelope {
            content: vec![boxed(&mut d, large)],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: vectorcraft_doc::live::EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
        };
        let clip = NodeKind::Group { children: vec![boxed(&mut d, place), boxed(&mut d, large)], clip: true };
        // The two halves of the place clip together.
        let halves = vec![boxed(&mut d, Rect::new(100.0, 100.0, 200.0, 150.0)), boxed(&mut d, Rect::new(100.0, 150.0, 200.0, 200.0))];
        let halves = Arc::new(Node::group(d.alloc_id(), halves));
        let clip_by_group = NodeKind::Group { children: vec![halves, boxed(&mut d, large)], clip: true };
        // These two overlap in the place, and the group clips to their overlap.
        let wide = vec![boxed(&mut d, Rect::new(80.0, 100.0, 200.0, 220.0)), boxed(&mut d, Rect::new(100.0, 90.0, 230.0, 200.0))];
        let mut wide = Node::group(d.alloc_id(), wide);
        wide.extras_mut().clip_intersect = true;
        let clip_by_overlap = NodeKind::Group { children: vec![Arc::new(wide), boxed(&mut d, large)], clip: true };
        // The second member is a clip group, which clips to where its two clipping paths overlap.
        // What the two cover together reaches past the place inside the first member too.
        let sides = vec![boxed(&mut d, Rect::new(100.0, 80.0, 230.0, 200.0)), boxed(&mut d, Rect::new(60.0, 90.0, 200.0, 230.0))];
        let mut sides = Node::group(d.alloc_id(), sides);
        sides.extras_mut().clip_intersect = true;
        let nested = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(sides), boxed(&mut d, large)], clip: true }));
        let members = vec![boxed(&mut d, Rect::new(80.0, 100.0, 230.0, 220.0)), nested];
        let mut members = Node::group(d.alloc_id(), members);
        members.extras_mut().clip_intersect = true;
        let clip_by_nested = NodeKind::Group { children: vec![Arc::new(members), boxed(&mut d, large)], clip: true };
        // A plain group adds the overlap of a clip group in it to the rest of the place.
        let sides = vec![boxed(&mut d, Rect::new(100.0, 80.0, 230.0, 150.0)), boxed(&mut d, Rect::new(60.0, 100.0, 200.0, 230.0))];
        let mut sides = Node::group(d.alloc_id(), sides);
        sides.extras_mut().clip_intersect = true;
        let nested = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(sides), boxed(&mut d, large)], clip: true }));
        let beside = vec![nested, boxed(&mut d, Rect::new(100.0, 150.0, 200.0, 200.0))];
        let beside = Arc::new(Node::group(d.alloc_id(), beside));
        let clip_by_group_of_nested = NodeKind::Group { children: vec![beside, boxed(&mut d, large)], clip: true };
        grid(2).store(&mut d);
        set_attachment(d.node_mut(path).unwrap(), Plane::Left, 0.0);
        let g = PerspectiveGrid::current(&d);
        let want = g.plane_bounds(&d, &[path]).unwrap().2;
        let objects = [
            ("envelope", envelope),
            ("clip group", clip),
            ("clip group with a group of paths", clip_by_group),
            ("clip group with overlapping paths", clip_by_overlap),
            ("clip group with a nested clip group", clip_by_nested),
            ("clip group with a group that holds a nested clip group", clip_by_group_of_nested),
        ];
        for (what, kind) in objects {
            let id = d.alloc_id();
            let mut n = Node::new(id, kind);
            set_attachment(&mut n, Plane::Left, 0.0);
            d.insert(Some(layer), 0, n).unwrap();
            let got = g.plane_bounds(&d, &[id]).unwrap().2;
            for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                assert!((a - b).abs() < 1e-6, "{what}: {got:?}, not {want:?}");
            }
        }
    }

    /// The perspective box of a clip group that clips to where its members overlap is that of the
    /// overlap once the group has been projected onto the plane, as for a path projected with it. The
    /// page box of the projected overlap covers more of the plane.
    #[test]
    fn plane_bounds_of_a_projected_overlap_clip_are_those_of_the_overlap() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let mut boxed = |r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
        let whole = Rect::new(440.0, 350.0, 560.0, 410.0);
        // The two members overlap at (450, 360)–(550, 400), where the path lies.
        let members = [Rect::new(440.0, 360.0, 550.0, 410.0), Rect::new(450.0, 350.0, 560.0, 400.0)].map(|r| Arc::new(boxed(r))).to_vec();
        let clipped = Arc::new(boxed(whole));
        let path = boxed(Rect::new(450.0, 360.0, 550.0, 400.0));
        let mut overlap = Node::group(d.alloc_id(), members);
        overlap.extras_mut().clip_intersect = true;
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(overlap), clipped], clip: true });
        let h = g.keep_shape_homography(Plane::Right, whole).unwrap();
        let [clip, path] = [clip, path].map(|mut n| {
            assert!(super::super::project_node(&mut n, &h));
            set_attachment(&mut n, Plane::Right, 0.0);
            d.insert(Some(layer), 0, n).unwrap()
        });
        let want = g.plane_bounds(&d, &[path]).unwrap().2;
        let hi = g.homography_at(Plane::Right, 0.0).unwrap().inverse().unwrap();
        let page = hi.map_rect_bbox(d.node(path).unwrap().geometric_bounds().unwrap()).unwrap();
        assert!(page.height() > want.height() + 1.0, "{page:?} covers more than {want:?}");
        let got = g.plane_bounds(&d, &[clip]).unwrap().2;
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 1e-6, "{got:?}, not {want:?}");
        }
    }

    /// The perspective box of type is that of a path that fills the type's box and was projected with
    /// it, also in a group, in a blend and as a clipping path, and after a turn on the plane. The page
    /// box of the type covers a part of the plane at least 50 pt taller. The points that have to be in
    /// front of the viewer are the corners of the same box.
    #[test]
    fn plane_bounds_measure_type_by_its_own_box_on_the_plane() {
        use vectorcraft_doc::{TextKind, TextObject};
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let place = Rect::new(450.0, 360.0, 550.0, 400.0);
        let mut point = TextObject::point(Point::new(450.0, 390.0), "Type", Default::default());
        point.cached_bounds = Some(Rect::new(0.0, -30.0, 100.0, 10.0));
        let mut area = point.clone();
        area.xf = Affine::IDENTITY;
        area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(place) };
        assert_eq!([point.bounds(), area.bounds()], [Some(place); 2]);
        let boxed = |d: &mut Document, r: Rect| {
            let path = craft_geom::shapes::rectangle(r);
            Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art())
        };
        let text = |d: &mut Document, t: &TextObject| Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
        let group = |children: Vec<Node>, clip: bool| NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip };
        let large = Rect::new(440.0, 350.0, 560.0, 410.0);
        let in_group = group(vec![text(&mut d, &point)], false);
        let keys = [text(&mut d, &point), text(&mut d, &area)].map(Arc::new).to_vec();
        let blend = NodeKind::Blend { children: keys, spec: Box::default() };
        let clip = group(vec![text(&mut d, &point), boxed(&mut d, large)], true);
        // The clipping path is where the type and a larger path overlap.
        let members = [text(&mut d, &point), boxed(&mut d, large)].map(Arc::new).to_vec();
        let mut overlap = Node::group(d.alloc_id(), members);
        overlap.extras_mut().clip_intersect = true;
        let clip_by_overlap = group(vec![overlap, boxed(&mut d, large)], true);
        let objects = [
            ("point type", NodeKind::Text(Box::new(point))),
            ("area type", NodeKind::Text(Box::new(area))),
            ("type in a group", in_group),
            ("a blend of type", blend),
            ("type as a clipping path", clip),
            ("type in an overlap that clips", clip_by_overlap),
        ];
        let path = group(vec![boxed(&mut d, place)], false);
        let mut add = |kind: NodeKind| {
            let mut n = Node::new(d.alloc_id(), kind);
            set_attachment(&mut n, Plane::Right, 0.0);
            d.insert(Some(layer), 0, n).unwrap()
        };
        let path = add(path);
        let objects = objects.map(|(what, kind)| (what, add(kind)));
        let attach = g.keep_shape_homography(Plane::Right, place).unwrap();
        let turn = Affine::translate((-40.0, 20.0)) * Affine::rotate(20f64.to_radians());
        let turn = g.transform_map(Plane::Right, 0.0, turn, 0.0).unwrap();
        let hi = g.homography_at(Plane::Right, 0.0).unwrap().inverse().unwrap();
        for (step, map) in [("attached", attach), ("turned", turn)] {
            for id in objects.iter().map(|(_, id)| *id).chain([path]) {
                assert!(super::super::project_node(d.node_mut(id).unwrap(), &map));
            }
            let want = g.plane_bounds(&d, &[path]).unwrap().2;
            let page = hi.map_rect_bbox(d.node(path).unwrap().geometric_bounds().unwrap()).unwrap();
            assert!(page.height() > want.height() + 50.0, "{step}: {page:?} covers more than {want:?}");
            for (what, id) in &objects {
                let got = g.plane_bounds(&d, &[*id]).unwrap().2;
                for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                    assert!((a - b).abs() < 1e-6, "{what}, {step}: {got:?}, not {want:?}");
                }
            }
            let symbols = d.symbol_boxes();
            for (what, id) in &objects[..2] {
                let n = d.node(*id).unwrap();
                let mut points = vec![];
                super::super::collect_points_with(n, &symbols, &mut points);
                assert_eq!(points, n.projected_corners(&symbols).unwrap(), "{what}, {step}");
            }
        }
    }

    /// The perspective box of type in a round frame that was turned before it went onto the plane is that
    /// of the frame's path. The empty corners of the frame's own box, turned with it, do not count.
    #[test]
    fn plane_bounds_of_type_in_a_turned_round_frame_fit_the_frame() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let circle = craft_geom::shapes::ellipse(Rect::new(-30.0, -30.0, 30.0, 30.0));
        let xf = Affine::translate((500.0, 380.0)) * Affine::rotate(45f64.to_radians());
        let mut text = vectorcraft_doc::TextObject::point(Point::ORIGIN, "Type", Default::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame: circle.clone() };
        text.xf = xf;
        let place = text.bounds().unwrap();
        let own = text.placed_corners().unwrap();
        assert!(own[0].distance(own[2]) > 1.4 * place.width(), "{own:?} reaches past {place:?}");
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let path = Node::path(d.alloc_id(), circle.transformed(xf), vectorcraft_doc::Appearance::default_art());
        let attach = g.keep_shape_homography(Plane::Right, place).unwrap();
        let [id, path] = [text, path].map(|mut n| {
            set_attachment(&mut n, Plane::Right, 0.0);
            assert!(super::super::project_node(&mut n, &attach));
            d.insert(Some(layer), 0, n).unwrap()
        });
        let [got, want] = [id, path].map(|id| g.plane_bounds(&d, &[id]).unwrap().2);
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 1e-6, "{got:?}, not {want:?}");
        }
    }

    /// The perspective box of a turned image or placed document is that of a path along its frame, also
    /// when it is a clipping path. The page box of the frame covers a part of the plane at least 10 pt
    /// taller. The corners of the frame are the points that have to be in front of the viewer.
    #[test]
    fn plane_bounds_measure_a_turned_image_and_placed_document_by_their_frame() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let xf = Affine::translate((450.0, 350.0)) * Affine::rotate(20f64.to_radians());
        let frame = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)).transformed(xf);
        let image = vectorcraft_doc::ImageObject {
            key: "turned-image".into(),
            width: 100,
            height: 50,
            xf,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let page = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("page.pdf"),
            key: "turned-page".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 50.0,
            xf,
            placement: Default::default(),
        };
        let kinds = [("an image", NodeKind::Image(Box::new(image))), ("a placed document", NodeKind::PlacedDocument(Box::new(page)))];
        let add = |d: &mut Document, mut n: Node| {
            set_attachment(&mut n, Plane::Right, 0.0);
            d.insert(Some(layer), 0, n).unwrap()
        };
        let path = Node::path(d.alloc_id(), frame.clone(), vectorcraft_doc::Appearance::default_art());
        let path = add(&mut d, path);
        let mut objects = vec![];
        for (what, kind) in kinds {
            let alone = Node::new(d.alloc_id(), kind.clone());
            objects.push((what.to_string(), add(&mut d, alone)));
            let clipped = craft_geom::shapes::rectangle(Rect::new(430.0, 340.0, 560.0, 440.0));
            let clipped = Node::path(d.alloc_id(), clipped, vectorcraft_doc::Appearance::default_art());
            let children = [Node::new(d.alloc_id(), kind), clipped].map(Arc::new).to_vec();
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            objects.push((format!("{what} as a clipping path"), add(&mut d, clip)));
        }
        let want = g.plane_bounds(&d, &[path]).unwrap().2;
        let hi = g.homography_at(Plane::Right, 0.0).unwrap().inverse().unwrap();
        let page = hi.map_rect_bbox(frame.bounds().unwrap()).unwrap();
        assert!(page.height() > want.height() + 10.0, "{page:?} covers more than {want:?}");
        let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)].map(|c| xf * Point::from(c));
        let symbols = d.symbol_boxes();
        for (what, id) in &objects {
            let got = g.plane_bounds(&d, &[*id]).unwrap().2;
            for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                assert!((a - b).abs() < 1e-6, "{what}: {got:?}, not {want:?}");
            }
            // The points of a clip group take in those of the clipped rectangle.
            let n = d.node(*id).unwrap();
            if n.children().is_some() {
                continue;
            }
            let mut points = vec![];
            super::super::collect_points_with(n, &symbols, &mut points);
            let at = |p: &Point, list: &[Point]| list.iter().any(|q| p.distance(*q) < 1e-9);
            let same = points.iter().all(|p| at(p, &corners)) && corners.iter().all(|p| at(p, &points));
            assert!(same, "{what}: the horizon check reads {points:?}, not {corners:?}");
        }
    }

    /// Type whose projection puts part of its box behind the viewer has the perspective box of its flat
    /// box, and the corners of that flat box have to be in front of the viewer.
    #[test]
    fn plane_bounds_of_type_partly_behind_the_viewer_are_those_of_its_flat_box() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let place = Rect::new(450.0, 360.0, 550.0, 400.0);
        let mut text = vectorcraft_doc::TextObject::point(Point::new(450.0, 390.0), "Type", Default::default());
        text.cached_bounds = Some(Rect::new(0.0, -30.0, 100.0, 10.0));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        // Points to the right of x = 500 are behind the viewer.
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.002, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..Default::default() }));
        let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(place), vectorcraft_doc::Appearance::default_art());
        let [id, path] = [n, path].map(|mut n| {
            set_attachment(&mut n, Plane::Right, 0.0);
            d.insert(Some(layer), 0, n).unwrap()
        });
        let symbols = d.symbol_boxes();
        let n = d.node(id).unwrap();
        assert!(n.projected_corners(&symbols).is_none(), "part of the box is behind the viewer");
        let mut points = vec![];
        super::super::collect_points_with(n, &symbols, &mut points);
        assert_eq!(points, super::super::rect_corners(place));
        let [got, want] = [id, path].map(|id| g.plane_bounds(&d, &[id]).unwrap().2);
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 1e-6, "{got:?}, not {want:?}");
        }
    }

    /// The perspective box of a blend takes in the line its steps follow, which here bows past the key
    /// objects. An end of a stored spine that lies away from its key object is measured at the key
    /// object, where the blend draws it.
    #[test]
    fn plane_bounds_of_a_blend_take_in_its_spine() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let (start, bow, end) = (Point::new(120.0, 120.0), Point::new(160.0, 220.0), Point::new(200.0, 120.0));
        let line = |end: Point| craft_geom::PathData::single(craft_geom::SubPath::polyline(&[start, bow, end], false));
        let keys = [start, end].map(|p| {
            let key = craft_geom::shapes::rectangle(Rect::from_center_size(p, (20.0, 20.0)));
            Arc::new(Node::path(d.alloc_id(), key, vectorcraft_doc::Appearance::default_art()))
        });
        let spine = Node::path(d.alloc_id(), line(end), vectorcraft_doc::Appearance::default_art());
        let mut plane_box = |kind: NodeKind| {
            let mut n = Node::new(d.alloc_id(), kind);
            set_attachment(&mut n, Plane::Left, 0.0);
            let id = d.insert(Some(layer), 0, n).unwrap();
            g.plane_bounds(&d, &[id]).unwrap().2
        };
        let keys_alone = plane_box(NodeKind::Group { children: keys.to_vec(), clip: false });
        let [first, last] = keys.clone();
        let want = plane_box(NodeKind::Group { children: vec![first, last, Arc::new(spine)], clip: false });
        assert!(want.height() > keys_alone.height() + 1.0, "{want:?} reaches past {keys_alone:?}");
        for (what, spine, key_anchors) in [("spread keys", line(end), vec![]), ("a pinned end", line(Point::new(320.0, 120.0)), vec![0, 2])] {
            let spec = vectorcraft_doc::BlendSpec { spine: Some(spine), key_anchors, ..Default::default() };
            let got = plane_box(NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
            for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                assert!((a - b).abs() < 1e-6, "{what}: {got:?}, not {want:?}");
            }
        }
        // A blend with a single key object left has no steps, so its spine does not count.
        let one = keys[..1].to_vec();
        let alone = plane_box(NodeKind::Group { children: one.clone(), clip: false });
        let spec = vectorcraft_doc::BlendSpec { spine: Some(line(end)), ..Default::default() };
        assert_eq!(plane_box(NodeKind::Blend { children: one, spec: Box::new(spec) }), alone);
    }

    /// The perspective box of a blend without a spine of its own is that of its key objects. The art of
    /// these instances lies 200 pt to the right of the line between their origins, and 300 pt below it.
    #[test]
    fn plane_bounds_of_a_blend_without_a_spine_are_those_of_its_key_objects() {
        let mut d = Document::new(800.0, 600.0);
        let layer = d.layers[0].id;
        let art = craft_geom::shapes::rectangle(Rect::new(200.0, 300.0, 300.0, 340.0));
        let art = Node::path(d.alloc_id(), art, vectorcraft_doc::Appearance::default_art());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let keys = [250.0, 290.0].map(|x| {
            let xf = Affine::translate((x, 60.0));
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf }))
        });
        let mut plane_box = |kind: NodeKind| {
            let mut n = Node::new(d.alloc_id(), kind);
            set_attachment(&mut n, Plane::Right, 0.0);
            let id = d.insert(Some(layer), 0, n).unwrap();
            g.plane_bounds(&d, &[id]).map(|b| b.2)
        };
        let want = plane_box(NodeKind::Group { children: keys.to_vec(), clip: false });
        assert!(want.is_some());
        for no_spine in [false, true] {
            let spec = vectorcraft_doc::BlendSpec { no_spine, ..Default::default() };
            let got = plane_box(NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
            assert_eq!(got, want, "no_spine {no_spine}");
        }
    }

    /// A layer on a plane keeps its perspective box when all of its objects are hidden, and a hidden
    /// object beside a shown one does not count.
    #[test]
    fn plane_bounds_of_a_layer_measure_its_shown_objects_first() {
        let (mut d, shown) = doc_with_rect();
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let large = craft_geom::shapes::rectangle(Rect::new(60.0, 60.0, 300.0, 300.0));
        let mut hidden = Node::path(id, large, vectorcraft_doc::Appearance::default_art());
        hidden.visible = false;
        d.insert(Some(layer), 0, hidden).unwrap();
        grid(2).store(&mut d);
        for id in [layer, shown] {
            set_attachment(d.node_mut(id).unwrap(), Plane::Left, 0.0);
        }
        let g = PerspectiveGrid::current(&d);
        let path = g.plane_bounds(&d, &[shown]).unwrap().2;
        assert_eq!(g.plane_bounds(&d, &[layer]).unwrap().2, path);
        d.node_mut(shown).unwrap().visible = false;
        let all = g.plane_bounds(&d, &[layer]).unwrap().2;
        assert!(all.width() > path.width() && all.height() > path.height(), "{all:?} holds more than {path:?}");
    }

    /// An image and an Intertwine group are moved onto a plane as a whole, so all four corners of their
    /// box have to be in front of the viewer. With one corner behind it, the plane cannot measure them
    /// once they are projected, although two opposite corners of the box and every member of the
    /// Intertwine group are in front.
    #[test]
    fn an_object_moved_as_a_whole_needs_its_whole_box_in_front_of_the_viewer() {
        // The depth is 1 at the top left, the center and the bottom right of the 100 pt box, -1 at its
        // top right and 3 at its bottom left. The derivative at the center takes the bottom left corner
        // to (-100, 0), which `hi` puts at depth -1.
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.02, 0.02, 1.0]]);
        let hi = h.inverse().unwrap();
        let place = Rect::new(0.0, 0.0, 100.0, 100.0);
        let image = vectorcraft_doc::ImageObject {
            key: "image".into(),
            width: 100,
            height: 100,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut d = Document::new(500.0, 500.0);
        let members = [(0.0, 0.0), (0.0, 80.0), (80.0, 80.0)].map(|at| {
            let member = craft_geom::shapes::rectangle(Rect::from_origin_size(at, (20.0, 20.0)));
            Arc::new(Node::path(d.alloc_id(), member, vectorcraft_doc::Appearance::default_art()))
        });
        let mut on_members = vec![];
        for member in &members {
            super::super::collect_points_with(member, &d.symbol_boxes(), &mut on_members);
        }
        assert!(!on_members.is_empty());
        assert!(on_members.iter().all(|p| h.apply(*p).is_some()), "every member is in front of the viewer");
        let kinds = [("an image", NodeKind::Image(Box::new(image))), ("an Intertwine group", NodeKind::Intertwine { children: members.to_vec() })];
        for (what, kind) in kinds {
            let mut n = Node::new(d.alloc_id(), kind);
            let symbols = d.symbol_boxes();
            let mut points = vec![];
            super::super::collect_points_with(&n, &symbols, &mut points);
            assert_eq!(points, super::super::rect_corners(place), "{what}");
            let in_front: Vec<bool> = points.iter().map(|p| h.apply(*p).is_some()).collect();
            assert_eq!(in_front, [true, false, true, true], "{what}");
            assert!(super::super::project_node(&mut n, &h));
            assert!(mapped_bounds(&n, &hi, &symbols).is_err(), "{what}: the plane cannot measure it");
        }
    }

    /// Type drawn as a quad on the page is measured by the corners of that quad. A corner of the page
    /// box around the quad can be behind the viewer, as beside the slanted horizon of a three-point
    /// grid, while all of the type is in front.
    #[test]
    fn plane_bounds_of_projected_type_are_those_of_its_drawn_corners() {
        let mut d = Document::new(500.0, 500.0);
        let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "Hg", Default::default());
        text.cached_bounds = Some(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        // The type is drawn as a diamond about (50, 50), 70.7 pt from there to each corner.
        let turn = Affine::rotate_about(std::f64::consts::FRAC_PI_4, Point::new(50.0, 50.0));
        assert!(super::super::project_node(&mut n, &Homography::from_affine(turn)));
        // The horizon is x + y = 200: the diamond reaches 170.7, and the box around it 241.4.
        let hi = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, -0.01, 2.0]]);
        let page = n.geometric_bounds().unwrap();
        assert!(hi.apply(Point::new(page.x1, page.y1)).is_none(), "{page:?} reaches behind the viewer");
        let symbols = d.symbol_boxes();
        let drawn = n.projected_corners(&symbols).unwrap();
        let mut points = vec![];
        super::super::collect_points_with(&n, &symbols, &mut points);
        assert_eq!(points, drawn);
        let [a, b, c, e] = drawn.map(|p| hi.apply(p).unwrap());
        let want = Rect::from_points(a, b).union_pt(c).union_pt(e);
        assert_eq!(mapped_bounds(&n, &hi, &symbols).ok(), Some(Some(want)));
        // While Edit Text shows the type flat, the points are still those of its projection.
        let mut flat = n.clone();
        flat.extras_mut().perspective.as_deref_mut().unwrap().editing = true;
        assert_ne!(flat.projected_corners(&symbols).unwrap(), drawn);
        points.clear();
        super::super::collect_points_with(&flat, &symbols, &mut points);
        assert_eq!(points, drawn);
        // The type has the same box as the clipping path of a clip group.
        let art = craft_geom::shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0));
        let art = Node::path(vectorcraft_doc::NodeId(900), art, vectorcraft_doc::Appearance::default_art());
        let children = vec![Arc::new(n), Arc::new(art)];
        let clip = Node::new(vectorcraft_doc::NodeId(901), NodeKind::Group { children, clip: true });
        assert_eq!(mapped_bounds(&clip, &hi, &symbols).ok(), Some(Some(want)));
    }

    /// An Intertwine group has the box of its members on a plane while all four corners of its box on
    /// the page are in front of the viewer, and none once a corner without art is behind the viewer. A
    /// plain group of the same members has their box in both places.
    #[test]
    fn plane_bounds_of_an_intertwine_group_need_its_whole_box_in_front_of_the_viewer() {
        // `behind` puts the top right corner of the 100 pt box at depth -1, and the members at the
        // other three corners at 0.6 and more. `before` puts the whole box at depth 0.8 and more.
        let behind = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.02, 0.02, 1.0]]);
        let before = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.002, 0.002, 1.0]]);
        let mut d = Document::new(500.0, 500.0);
        let members = [(0.0, 0.0), (0.0, 80.0), (80.0, 80.0)].map(|at| {
            let member = craft_geom::shapes::rectangle(Rect::from_origin_size(at, (20.0, 20.0)));
            Arc::new(Node::path(d.alloc_id(), member, vectorcraft_doc::Appearance::default_art()))
        });
        let woven = Node::new(d.alloc_id(), NodeKind::Intertwine { children: members.to_vec() });
        let plain = Node::group(d.alloc_id(), members.to_vec());
        let symbols = d.symbol_boxes();
        let on = |n: &Node, hi: &Homography| mapped_bounds(n, hi, &symbols).ok().flatten();
        assert!(on(&plain, &behind).is_some(), "every member is in front of the viewer");
        assert!(mapped_bounds(&woven, &behind, &symbols).is_err());
        assert!(on(&plain, &before).is_some());
        assert_eq!(on(&woven, &before), on(&plain, &before));
        // The curve of this member reaches x = 124.4 and its handle x = 180, with the horizon at 150.
        // The group is measured by the corners of its box, which are in front of the viewer.
        let mut bow = craft_geom::SubPath::polyline(&[Point::new(80.0, 90.0), Point::new(80.0, 100.0)], true);
        bow.anchors[0].h_out = Point::new(180.0, 90.0);
        let bow = craft_geom::PathData::single(bow);
        let bow = Node::path(vectorcraft_doc::NodeId(900), bow, vectorcraft_doc::Appearance::default_art());
        let bowed = Node::new(vectorcraft_doc::NodeId(901), NodeKind::Intertwine { children: vec![Arc::new(bow)] });
        let beside = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0 / 150.0, 0.0, 1.0]]);
        let page = bowed.geometric_bounds().unwrap();
        assert!(page.x1 > 120.0 && page.x1 < 130.0, "{page:?}");
        assert_eq!(on(&bowed, &beside), beside.map_rect_bbox(page));
    }

    /// A blend's own spine goes onto the plane with its key objects, as the blend draws it, and each key
    /// object is on an anchor of it there. The points of that spine are among those that have to be in
    /// front of the viewer, and a stored end that the blend does not draw is not.
    #[test]
    fn projecting_a_blend_projects_its_spine() {
        let mut d = Document::new(800.0, 600.0);
        let [start, middle, end] = [(460.0, 380.0), (500.0, 373.0), (540.0, 366.0)].map(Point::from);
        let far = Point::new(-3000.0, 380.0);
        // The key objects, the stored spine and the anchors of it the key objects are pinned to.
        let cases = [
            ("key objects at the ends", vec![start, end], [start, end], vec![]),
            ("a stored end away from its key object", vec![start, end], [start, far], vec![0, 1]),
            ("a key object between the ends", vec![start, middle, end], [start, end], vec![]),
        ];
        let h = grid(2).keep_shape_homography(Plane::Right, Rect::new(450.0, 360.0, 550.0, 400.0)).unwrap();
        for (what, centers, stored, key_anchors) in cases {
            let mut key = |p: &Point| {
                let key = craft_geom::shapes::rectangle(Rect::from_center_size(*p, (20.0, 12.0)));
                Arc::new(Node::path(d.alloc_id(), key, vectorcraft_doc::Appearance::default_art()))
            };
            let children: Vec<_> = centers.iter().map(&mut key).collect();
            let spine = craft_geom::PathData::single(craft_geom::SubPath::polyline(&stored, false));
            let spec = vectorcraft_doc::BlendSpec { spine: Some(spine), key_anchors, ..Default::default() };
            let mut n = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
            let mut points = vec![];
            super::super::collect_points_with(&n, &d.symbol_boxes(), &mut points);
            let left = points.iter().fold(f64::INFINITY, |x, p| x.min(p.x));
            assert_eq!(left, 450.0, "{what}: the spine starts inside the first key object");
            for p in &centers {
                assert!(points.iter().any(|q| q.distance(*p) < 0.01), "{what}: {points:?} hold {p:?}");
            }
            assert!(super::super::project_node(&mut n, &h));
            let NodeKind::Blend { children, spec } = &n.kind else { panic!("a blend") };
            let drawn = vectorcraft_doc::live::blend_layout_line(children, spec).unwrap();
            let [stored, drawn] = [spec.spine.as_ref(), Some(&drawn)].map(|p| p.unwrap().bounds().unwrap());
            for (a, b) in [(stored.x0, drawn.x0), (stored.y0, drawn.y0), (stored.x1, drawn.x1), (stored.y1, drawn.y1)] {
                assert!((a - b).abs() < 1e-9, "{what}: the stored spine is the drawn one, {stored:?} and {drawn:?}");
            }
            let anchors = &spec.spine.as_ref().unwrap().subpaths[0].anchors;
            assert_eq!(anchors.len(), centers.len(), "{what}");
            assert_eq!(spec.key_anchors, (0..).take(centers.len()).collect::<Vec<u32>>(), "{what}");
            for ((a, key), p) in anchors.iter().zip(children).zip(centers) {
                let on_plane = key.geometric_bounds().unwrap().center();
                assert!(a.p.distance(on_plane) < 1e-9, "{what}: {:?}, not {on_plane:?}", a.p);
                assert!(h.apply(p).unwrap().distance(p) > 1.0, "{what}: {p:?} moves");
            }
        }
    }

    /// A symbol instance whose art reaches past the horizon of its plane keeps a perspective box: the box
    /// of the 20 pt square that an instance without art has. So does a repeat of one, and an instance beside
    /// it in the repeat still counts by its art.
    #[test]
    fn plane_bounds_keep_an_instance_whose_art_reaches_past_the_horizon() {
        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        for (name, art) in [("Long", Rect::new(-1e5, -10.0, 1e5, 10.0)), ("Beside", Rect::new(20.0, 10.0, 40.0, 30.0))] {
            let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(art), vectorcraft_doc::Appearance::default_art());
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art) });
        }
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let hi = g.homography_at(Plane::Left, 0.0).unwrap().inverse().unwrap();
        assert!([-1e5, 1e5].iter().any(|x| hi.apply(Point::new(150.0 + x, 150.0)).is_none()), "the art reaches past the horizon");
        for (repeated, beside) in [(false, false), (true, false), (true, true)] {
            let [long, none] = ["Long", "None"].map(|symbol| {
                let instance =
                    |id, symbol: &str| Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((150.0, 150.0)) });
                let mut n = instance(d.alloc_id(), symbol);
                if repeated {
                    let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: Point::new(150.0, 150.0) };
                    let mut source = vec![std::sync::Arc::new(n)];
                    if beside {
                        source.push(std::sync::Arc::new(instance(d.alloc_id(), "Beside")));
                    }
                    n = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source }));
                }
                set_attachment(&mut n, Plane::Left, 0.0);
                let id = n.id;
                d.insert(Some(layer), 0, n).unwrap();
                id
            });
            let want = g.plane_bounds(&d, &[none]).expect("the square is before the horizon");
            assert_eq!(g.plane_bounds(&d, &[long]), Some(want), "repeated: {repeated}, beside another: {beside}");
        }
    }

    /// A path that reaches past the horizon is left out of an edit of it and other objects, and so are
    /// a group that holds such a path and the members of that group, unless the group clips the path
    /// before the horizon. Objects on other planes, flat ones and an empty group stay in. A selection of
    /// nothing else is edited.
    #[test]
    fn edits_leave_out_a_path_past_the_horizon_beside_other_objects() {
        let (mut d, left) = doc_with_rect();
        let layer = d.layers[0].id;
        let mut add = |rect: Rect, plane: Option<Plane>| {
            let id = d.alloc_id();
            let mut n = Node::path(id, craft_geom::shapes::rectangle(rect), vectorcraft_doc::Appearance::default_art());
            if let Some(plane) = plane {
                set_attachment(&mut n, plane, 0.0);
            }
            d.insert(Some(layer), 0, n).unwrap();
            id
        };
        // The horizon of the left plane is the upright line through its vanishing point, at x 16.
        let crossing = add(Rect::new(0.0, 100.0, 60.0, 140.0), Some(Plane::Left));
        let right = add(Rect::new(500.0, 300.0, 560.0, 340.0), Some(Plane::Right));
        let flat = add(Rect::new(300.0, 20.0, 340.0, 60.0), None);
        set_attachment(d.node_mut(left).unwrap(), Plane::Left, 0.0);
        let mut add_group = |rects: &[Rect], clip: bool| {
            let children: Vec<_> = rects
                .iter()
                .map(|r| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(*r), vectorcraft_doc::Appearance::default_art()))
                .map(std::sync::Arc::new)
                .collect();
            let member = children.first().map(|c| c.id);
            let mut n = Node::new(d.alloc_id(), NodeKind::Group { children, clip });
            set_attachment(&mut n, Plane::Left, 0.0);
            let id = n.id;
            d.insert(Some(layer), 0, n).unwrap();
            (id, member)
        };
        let (empty, _) = add_group(&[], false);
        let held = [Rect::new(100.0, 300.0, 140.0, 340.0), Rect::new(0.0, 300.0, 60.0, 340.0)];
        let (group, member) = add_group(&held, false);
        let member = member.unwrap();
        let (clipping, clip_path) = add_group(&held, true);
        let (clipped, _) = add_group(&[held[1], held[0]], true);
        let clip_path = clip_path.unwrap();
        set_attachment(d.node_mut(clip_path).unwrap(), Plane::Left, 0.0);
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        assert_eq!(g.plane_bounds(&d, &[crossing]), None);
        assert_eq!(g.plane_bounds(&d, &[crossing, left]), g.plane_bounds(&d, &[left]), "the box leaves it out");
        assert_eq!(g.plane_bounds(&d, &[clipping]), g.plane_bounds(&d, &[clip_path]), "a clip group is measured by its clipping path");
        let edited = |ids: &[NodeId]| {
            let targets = g.selection_targets(&d, ids);
            (g.left_out(&d, &targets), g.editable_together(&d, targets))
        };
        assert_eq!(edited(&[crossing, left, right, flat, empty]), (vec![crossing], vec![left, right, flat, empty]));
        assert_eq!(edited(&[right, crossing]), (vec![crossing], vec![right]));
        assert_eq!(edited(&[crossing, flat]), (vec![crossing], vec![flat]));
        assert_eq!(edited(&[member, left, group]), (vec![group], vec![left]), "a member stays with its group");
        assert_eq!(edited(&[clipping, clipped, left]), (vec![clipped], vec![clipping, left]), "a clipping path decides");
        for ids in [vec![crossing], vec![group], vec![crossing, empty], vec![flat], vec![]] {
            assert_eq!(edited(&ids), (vec![], ids));
        }
    }

    /// A clip group that clips by the overlap of its members is measured by that overlap when a member
    /// reaches past the horizon and the overlap does not, so an edit takes it with other objects. It is
    /// left out when the overlap reaches past the horizon too.
    #[test]
    fn a_clip_group_is_measured_by_the_overlap_before_the_horizon() {
        let (mut d, left) = doc_with_rect();
        let layer = d.layers[0].id;
        let boxed =
            |d: &mut Document, r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
        let add = |d: &mut Document, mut n: Node| {
            set_attachment(&mut n, Plane::Left, 0.0);
            d.insert(Some(layer), 0, n).unwrap()
        };
        // The horizon of the left plane is the upright line through its vanishing point, at x 16.
        let crossing = Rect::new(0.0, 300.0, 140.0, 340.0);
        let mut clip_by = |second: Rect| {
            let masks = [crossing, second].map(|r| Arc::new(boxed(&mut d, r))).to_vec();
            let mut masks = Node::group(d.alloc_id(), masks);
            masks.extras_mut().clip_intersect = true;
            let children = vec![Arc::new(masks), Arc::new(boxed(&mut d, Rect::new(90.0, 280.0, 220.0, 350.0)))];
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            add(&mut d, clip)
        };
        let before = clip_by(Rect::new(100.0, 290.0, 200.0, 330.0));
        let past = clip_by(Rect::new(10.0, 290.0, 200.0, 330.0));
        let overlap = boxed(&mut d, Rect::new(100.0, 300.0, 140.0, 330.0));
        let overlap = add(&mut d, overlap);
        set_attachment(d.node_mut(left).unwrap(), Plane::Left, 0.0);
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let [got, want] = [before, overlap].map(|id| g.plane_bounds(&d, &[id]).expect("the overlap is before the horizon").2);
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 1e-6, "{got:?}, not {want:?}");
        }
        assert_eq!(g.plane_bounds(&d, &[past]), None);
        assert_eq!(g.left_out(&d, &[before, past, left]), [past]);
    }

    /// A curve that stays before the horizon has bounds although a direction handle reaches past it. One
    /// that reaches the horizon has none.
    #[test]
    fn a_handle_past_the_horizon_leaves_its_curve_measured() {
        let g = grid(2);
        let hi = g.homography(Plane::Left).unwrap().inverse().unwrap();
        // The horizon of the left plane is the upright line through its vanishing point.
        let at = |x: f64, y: f64| Point::new(g.vp_left + x, y);
        let curve = |reach: f64| {
            let path = craft_geom::PathData::from_bezpath(&{
                let mut b = craft_geom::BezPath::new();
                b.move_to(at(60.0, 300.0));
                b.curve_to(at(reach, 310.0), at(reach, 330.0), at(60.0, 340.0));
                b
            });
            Node::path(NodeId(1), path, vectorcraft_doc::Appearance::default_art())
        };
        let measure = |reach: f64| mapped_bounds(&curve(reach), &hi, &Document::new(800.0, 600.0).symbol_boxes()).ok().flatten();
        // The curve comes three quarters of the way to its handles: to 7.5 before the horizon, then to 7.5 past it.
        assert!(hi.apply(at(-10.0, 310.0)).is_none(), "the handles are past the horizon");
        let b = measure(-10.0).expect("the curve stays before the horizon");
        let tip = hi.apply(at(7.5, 320.0)).unwrap();
        assert!(b.inflate(1e-6, 1e-6).contains(tip), "{b:?} holds the tip of the curve, {tip:?}");
        assert_eq!(measure(-30.0), None, "the curve reaches past the horizon");
    }

    /// Compound paths are edited whole according to their attachments, including when nested.
    /// A listed object goes with its listed ancestor, including a layer.
    #[test]
    fn edit_targets_are_the_outermost_objects_with_compound_paths_whole() {
        let (mut d, rect) = doc_with_rect();
        let layer = d.layers[0].id;
        let [compound, path, group] = [(); 3].map(|_| d.alloc_id());
        let member =
            Node::path(path, craft_geom::shapes::rectangle(Rect::new(500.0, 300.0, 540.0, 340.0)), vectorcraft_doc::Appearance::default_art());
        let kind = NodeKind::Compound { children: vec![std::sync::Arc::new(member)], rule: Default::default() };
        d.insert(Some(layer), 0, Node::group(group, vec![std::sync::Arc::new(Node::new(compound, kind))])).unwrap();
        grid(2).store(&mut d);
        let g = PerspectiveGrid::current(&d);
        let targets = |d: &Document, ids: &[NodeId]| g.edit_targets(d, ids);
        assert_eq!(targets(&d, &[path, rect, compound, path]), [compound, rect], "each once, in the order listed");
        assert_eq!(targets(&d, &[path, rect, group]), [rect, group]);
        assert_eq!(targets(&d, &[layer, rect]), [layer]);
        set_attachment(d.node_mut(path).unwrap(), Plane::Right, 0.0);
        assert_eq!(targets(&d, &[path]), [path], "only the path is in perspective");
        set_attachment(d.node_mut(compound).unwrap(), Plane::Left, 0.0);
        assert_eq!(targets(&d, &[path]), [compound]);

        let outer = d.alloc_id();
        let inner = d.remove(compound).unwrap();
        let kind = NodeKind::Compound { children: vec![inner], rule: Default::default() };
        let mut outer_node = Node::new(outer, kind);
        set_attachment(&mut outer_node, Plane::Right, 0.0);
        d.insert(Some(group), 0, outer_node).unwrap();
        let nested_targets = targets(&d, &[path]);
        assert_eq!(nested_targets, [outer]);
        assert_eq!(targets(&d, &nested_targets), nested_targets);
    }

    #[test]
    fn selection_tool_scales_with_handles_and_5_moves_perpendicular() {
        let (mut d, id) = doc_with_rect();
        grid(2).store(&mut d);
        set_attachment(d.node_mut(id).unwrap(), Plane::Right, 0.0);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = cx(&d, &s, &p);
        let g = PerspectiveGrid::current(&d);
        let (plane, depth, rect) = g.plane_bounds(&d, &[id]).unwrap();
        assert_eq!((plane, depth), (Plane::Right, 0.0));
        let h = g.homography(Plane::Right).unwrap();
        let mut t = PerspectiveSelectionTool::default();
        assert!(t.claims_key(&c, ToolKey::Left));
        // A corner handle scales.
        let corner = h.apply(Point::new(rect.x1, rect.y1)).unwrap();
        assert!(matches!(t.cursor(&c, corner, Mods::default()), Cursor::ResizeNwSe | Cursor::ResizeNeSw));
        // In a view turned 90° its cursor turns with the view.
        let mut turned = cx(&d, &s, &p);
        turned.screen = turned_view(90.0);
        assert_eq!(t.cursor(&turned, corner, Mods::default()), t.cursor(&c, corner, Mods::default()).turned(90.0));
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, corner.x, corner.y)), vec![Action::Begin("Scale in Perspective".into())]);
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, corner.x + 10.0, corner.y + 10.0));
        assert!(matches!(&acts[0], Action::Preview(cmd, _) if cmd == "perspective.transform"));
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, corner.x + 10.0, corner.y + 10.0)), vec![Action::Commit]);
        // Moving: 5 toggles the perpendicular move.
        let mid = h.apply(rect.center()).unwrap();
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, mid.x, mid.y));
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, mid.x + 20.0, mid.y));
        assert_eq!(acts[0], Action::Begin("Move in Perspective".into()));
        let Action::Preview(_, v) = &acts[1] else { panic!("{acts:?}") };
        assert_eq!(v["perpendicular"], json!(false));
        assert!(!t.claims_key(&c, ToolKey::Left), "busy");
        let acts = t.key(&c, ToolKey::Digit(5), Mods::default());
        let Action::Preview(cmd, v) = &acts[0] else { panic!("{acts:?}") };
        assert_eq!((cmd.as_str(), &v["perpendicular"], &v["to"]), ("perspective.move", &json!(true), &json!([mid.x + 20.0, mid.y])));
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.starts_with("dZ"))));
        assert!(matches!(t.key(&c, ToolKey::Digit(3), Mods::default()).as_slice(), [Action::Preview(cmd, _)] if cmd == "perspective.move"));
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, mid.x + 20.0, mid.y)), vec![Action::Commit]);
        assert!(!t.busy());
    }

    #[test]
    fn selection_move_shift_snaps_in_each_plane() {
        for plane in Plane::ALL {
            let g = grid(2);
            let h = g.homography(plane).unwrap();
            let from = h.apply(Point::new(50.0, 50.0)).unwrap();
            let mut d = Document::new(800.0, 600.0);
            let layer = d.layers[0].id;
            let id = d.alloc_id();
            d.insert(
                Some(layer),
                0,
                vectorcraft_doc::Node::path(
                    id,
                    craft_geom::shapes::rectangle(Rect::new(from.x - 20.0, from.y - 20.0, from.x + 20.0, from.y + 20.0)),
                    vectorcraft_doc::Appearance::default_art(),
                ),
            )
            .unwrap();
            g.store(&mut d);
            set_attachment(d.node_mut(id).unwrap(), plane, 0.0);
            let mut s = Selection::default();
            s.add(id);
            let p = paint();
            let c = cx(&d, &s, &p);
            let hi = h.inverse().unwrap();
            let start = hi.apply(from).unwrap();
            for (raw, expected) in [
                (Vec2::new(60.0, 12.0), Vec2::new(60.0, 0.0)),
                (Vec2::new(12.0, 60.0), Vec2::new(0.0, 60.0)),
                (Vec2::new(40.0, 50.0), Vec2::new(45.0, 45.0)),
            ] {
                let to = h.apply(start + raw).unwrap();
                let mut t = PerspectiveSelectionTool::default();
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
                let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Default::default() }));
                let Some(Action::Preview(cmd, v)) = acts.last() else { panic!("{acts:?}") };
                assert_eq!(cmd, "perspective.move");
                assert_eq!(v["to"], json!([to.x, to.y]));
                let raw_delta = hi.apply(to).unwrap() - start;
                let delta = constrain_move_delta(raw_delta).1;
                assert!((delta - expected).hypot() < 1e-6, "{plane:?}: {delta:?} != {expected:?}");
                assert_eq!(v["constrain"], json!(true));
            }
        }
    }

    #[test]
    fn selection_shift_preview_sends_raw_pointer_and_boolean_constraint() {
        let (mut d, id) = doc_with_rect();
        grid(2).store(&mut d);
        set_attachment(d.node_mut(id).unwrap(), Plane::Right, 0.0);
        let mut selection = Selection::default();
        selection.add(id);
        let p = paint();
        let c = cx(&d, &selection, &p);
        let h = PerspectiveGrid::current(&d).homography(Plane::Right).unwrap();
        let from = d.node(id).unwrap().geometric_bounds().unwrap().center();
        let start = h.inverse().unwrap().apply(from).unwrap();
        let to = h.apply(start + Vec2::new(60.0, 12.0)).unwrap();
        let mut tool = PerspectiveSelectionTool::default();
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Default::default() }));
        let Some(Action::Preview(command, params)) = actions.last() else { panic!("{actions:?}") };
        assert_eq!(command, "perspective.move");
        assert_eq!(params["to"], json!([to.x, to.y]));
        assert_eq!(params["constrain"], json!(true));
    }

    #[test]
    fn loose_move_preview_keeps_its_plane_when_the_active_plane_is_cleared() {
        let (mut d, id) = doc_with_rect();
        let mut g = grid(2);
        g.plane = Plane::Right;
        g.store(&mut d);
        let mut selection = Selection::default();
        selection.add(id);
        let p = paint();
        let from = d.node(id).unwrap().geometric_bounds().unwrap().center();
        let to = from + Vec2::new(30.0, 15.0);
        let mut tool = PerspectiveSelectionTool::default();
        let c = cx(&d, &selection, &p);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        assert!(matches!(actions.last(), Some(Action::Preview(_, params)) if params["plane"] == "right"));
        g.plane = Plane::None;
        g.store(&mut d);
        let c = cx(&d, &selection, &p);
        let actions = tool.key(&c, ToolKey::Digit(4), Mods::default());
        assert!(matches!(actions.last(), Some(Action::Preview(_, params)) if params["plane"] == "right"), "{actions:?}");
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x + 10.0, to.y));
        assert!(matches!(actions.last(), Some(Action::Preview(_, params)) if params["plane"] == "right"), "{actions:?}");
    }

    #[test]
    fn selection_move_recomputes_shift_copy_and_perpendicular() {
        let (mut d, id) = doc_with_rect();
        grid(2).store(&mut d);
        set_attachment(d.node_mut(id).unwrap(), Plane::Right, 0.0);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = cx(&d, &s, &p);
        let h = PerspectiveGrid::current(&d).homography(Plane::Right).unwrap();
        let from = d.node(id).unwrap().geometric_bounds().unwrap().center();
        let start = h.inverse().unwrap().apply(from).unwrap();
        let to = h.apply(start + Vec2::new(60.0, 12.0)).unwrap();
        let mut t = PerspectiveSelectionTool::default();
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        let plain = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        let Some(Action::Preview(_, raw)) = plain.last() else { panic!("{plain:?}") };
        assert_eq!(raw["to"], json!([to.x, to.y]));
        let shifted =
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, alt: true, ..Default::default() }));
        let Some(Action::Preview(_, snapped)) = shifted.last() else { panic!("{shifted:?}") };
        assert_eq!(snapped["copy"], json!(true));
        assert_eq!(snapped["constrain"], json!(true));
        assert_eq!(snapped["to"], raw["to"]);
        let perpendicular = t.key(&c, ToolKey::Digit(5), Mods { shift: true, alt: true, ..Default::default() });
        let Some(Action::Preview(_, depth)) = perpendicular.last() else { panic!("{perpendicular:?}") };
        assert_eq!(depth["to"], raw["to"]);
        assert!(depth.get("constrain").is_none());
        let in_plane = t.key(&c, ToolKey::Digit(5), Mods { shift: true, alt: true, ..Default::default() });
        let Some(Action::Preview(_, snapped_again)) = in_plane.last() else { panic!("{in_plane:?}") };
        assert_eq!(snapped_again["to"], snapped["to"]);
        let released = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        let Some(Action::Preview(_, raw_again)) = released.last() else { panic!("{released:?}") };
        assert_eq!(raw_again["to"], raw["to"]);
        assert!(raw_again.get("constrain").is_none());
    }

    /// A move on the plane and a drag of a plane widget, with either perspective tool, keep the
    /// copy they have shown once Alt is let go only with [`ToolContext::alt_drag_keeps_copy`] on;
    /// the next drag starts afresh. An Alt-press let go before the drag starts has shown no copy.
    #[test]
    fn perspective_drags_keep_their_copies_with_the_preference_on() {
        let (mut d, id) = doc_with_rect();
        grid(2).store(&mut d);
        set_attachment(d.node_mut(id).unwrap(), Plane::Right, 0.0);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mid = d.node(id).unwrap().geometric_bounds().unwrap().center();
        let widget = PerspectiveGrid::current(&d).plane_widgets()[0].1;
        let alt = Mods { alt: true, ..Default::default() };
        for keeps in [false, true] {
            let c = ToolContext { alt_drag_keeps_copy: keeps, ..cx(&d, &s, &p) };
            for (selection_tool, at) in [(true, mid), (true, widget), (false, widget)] {
                let mut t: Box<dyn Tool> =
                    if selection_tool { Box::<PerspectiveSelectionTool>::default() } else { Box::<PerspectiveGridTool>::default() };
                let mut copied = |kind, dx: f64, m: Mods| {
                    let a = t.pointer(&c, &PointerEvent::new(kind, at.x + dx, at.y).with_mods(m));
                    a.iter().find_map(|a| match a {
                        Action::Preview(_, v) => Some(v["copy"] == true || v["objects"] == "copy"),
                        _ => None,
                    })
                };
                let what = format!("keeps: {keeps}, Selection tool: {selection_tool}, from {at:?}");
                copied(PointerKind::Down, 0.0, alt);
                assert_eq!(copied(PointerKind::Drag, 10.0, Mods::default()), Some(false), "{what}: let go before the drag");
                assert_eq!(copied(PointerKind::Drag, 12.0, alt), Some(true), "{what}");
                assert_eq!(copied(PointerKind::Drag, 14.0, Mods::default()), Some(keeps), "{what}: Alt let go");
                copied(PointerKind::Up, 14.0, Mods::default());
                copied(PointerKind::Down, 0.0, Mods::default());
                assert_eq!(copied(PointerKind::Drag, 10.0, Mods::default()), Some(false), "{what}: the next drag");
            }
        }
    }

    #[test]
    fn escape_cancels_a_perspective_selection_drag() {
        let (mut d, id) = doc_with_rect();
        grid(2).store(&mut d);
        set_attachment(d.node_mut(id).unwrap(), Plane::Right, 0.0);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = cx(&d, &s, &p);
        let g = PerspectiveGrid::current(&d);
        let (_, _, rect) = g.plane_bounds(&d, &[id]).unwrap();
        let h = g.homography(Plane::Right).unwrap();
        let (corner, mid) = (h.apply(Point::new(rect.x1, rect.y1)).unwrap(), h.apply(rect.center()).unwrap());
        let widget = g.plane_widgets()[0].1;
        let mut t = PerspectiveSelectionTool::default();
        assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty(), "no drag: Escape is the shortcut's");
        for (what, at) in [("resize", corner), ("move", mid), ("plane", widget)] {
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y + 10.0));
            assert!(acts.iter().any(|a| matches!(a, Action::Preview(..))), "{what}: {acts:?}");
            assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}");
            assert!(!t.busy(), "{what}");
            assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { .. })), "{what}: the measurement goes");
            // The rest of the drag does nothing.
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 40.0, at.y)).is_empty(), "{what}");
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x + 40.0, at.y)).is_empty(), "{what}");
        }
        // A press that has not moved past the drag threshold has nothing to cancel.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, mid.x, mid.y));
        assert!(t.busy());
        assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty());
        assert!(!t.busy());
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, mid.x + 20.0, mid.y)).is_empty(), "no move begins");
    }

    #[test]
    fn resize_cursors_follow_the_handle_on_screen() {
        assert_eq!(resize_cursor(Vec2::new(1.0, 0.1)), Cursor::ResizeH);
        assert_eq!(resize_cursor(Vec2::new(0.1, -1.0)), Cursor::ResizeV);
        assert_eq!(resize_cursor(Vec2::new(1.0, -1.0)), Cursor::ResizeNeSw);
        assert_eq!(resize_cursor(Vec2::new(1.0, 1.0)), Cursor::ResizeNwSe);
        assert_eq!(resize_cursor(Vec2::new(-1.0, -1.0)), Cursor::ResizeNwSe);
    }
}
