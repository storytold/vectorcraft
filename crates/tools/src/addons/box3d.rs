//! 3D Box tool (`box3d`) and customizable shape state (`vc-shape-tools`), a built-in add-on.
//!
//! Dragging with the 3D Box tool draws a rotatable 3D box (`addon.shapes.box3d`) whose X, Y and Z
//! rotation angles and parallel/perspective projection flags are configurable in the Control bar
//! (`addon.shapes.configure` and `tool.setOption`). Extended parameters for rectangles, ellipses,
//! polygons, stars, spirals and 3D boxes are stored in the object's `vc-shape-tools` attribute
//! entry (left out of SVG export) while keeping standard `LiveShape` variants synced.

use craft_geom::corners::{cut_corners, path_corners};
use craft_geom::shapes::{self, CornerKind, EllipseMode};
use craft_geom::{Affine, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, Node, NodeKind, ellipse_arc_with_anchors};

use crate::guides::{DrawSnap, Leave};
use crate::select::past_mark;
use crate::shape::{box_params, space_moves, turned_box};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The 3D Box tool's id.
pub const ID: &str = "box3d";

/// Object data entry (`Node::extras`) that stores extended customizable shape parameters.
/// The `vc-` prefix marks it as internal so SVG export omits it from `data-*` attributes.
pub const KEY: &str = "vc-shape-tools";

/// The entry of a path whose anchors were edited since its shape was stored.
const EDITED: &str = "\"edited\"";

/// Maximum stored JSON length read back from a file: room for a 1000-point star's 2000 corner
/// radii and kinds.
const MAX_STORED: usize = 128 * 1024;

fn whole_mode() -> EllipseMode {
    EllipseMode::Whole
}

fn default_pie() -> (f64, f64) {
    (0.0, 360.0)
}

/// How far (pt) a point of an outline that a snap to the pixel grid moved may be from where its
/// stored shape puts it. One snap moves a segment at most half a point each way; the rest allows for
/// another snap after the object was scaled or its stroke weight changed.
const SNAP_TOLERANCE: f64 = 1.0;

/// [`SNAP_TOLERANCE`] for an outline that `m` draws: an object scaled up after a snap has the move
/// of the snap scaled with it.
fn snap_tolerance(m: Affine) -> f64 {
    let [a, b, c, d, _, _] = m.as_coeffs();
    SNAP_TOLERANCE * a.hypot(b).max(c.hypot(d)).max(1.0)
}

/// The `vc-shape-tools` entry of a path: the shape, and whether a snap to the pixel grid moved the
/// outline it drew. The note stays when the path is not pixel-aligned itself any more, as in a
/// pixel-aligned compound path or with the property turned off.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    shape: CustomShape,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    snapped: bool,
}

fn is_identity(xf: &Affine) -> bool {
    *xf == Affine::IDENTITY
}

/// Every anchor of `path` with its two handles (at the anchor when it has none), in order.
fn control_points(path: &PathData) -> Vec<Point> {
    path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out]).collect()
}

fn centroid(points: &[Point]) -> Vec2 {
    points.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2()) / points.len().max(1) as f64
}

/// The distance (pt) within which two outlines are the same: a thousandth of a point, or the
/// rounding of coordinates far from the origin.
fn same_tolerance(path: &PathData) -> f64 {
    let reach = path.anchors().map(|(_, _, a)| a.p.x.abs().max(a.p.y.abs())).fold(0.0, f64::max);
    (reach * 1e-9).max(1e-3)
}

/// Whether `drawn` mapped by `m` is `path`: the same subpaths and anchor kinds, with every anchor
/// and handle within `tolerance`.
fn same_outline(drawn: &PathData, path: &PathData, m: Affine, tolerance: f64) -> bool {
    drawn.subpaths.len() == path.subpaths.len()
        && drawn.subpaths.iter().zip(&path.subpaths).all(|(s, t)| {
            s.closed == t.closed
                && s.anchors.len() == t.anchors.len()
                && s.anchors.iter().zip(&t.anchors).all(|(a, b)| {
                    let near = |x: Point, y: Point| (m * x).distance(y) <= tolerance;
                    a.kind == b.kind && near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out)
                })
        })
}

/// The affine map that takes the points `from` nearest to the points `to` (least squares), one for
/// one. Points on one line do not show a scale across it, so they give a map that only moves.
/// `None` without points or when a coordinate is not finite.
fn fit_affine(from: &[Point], to: &[Point]) -> Option<Affine> {
    if from.is_empty() || from.len() != to.len() {
        return None;
    }
    let (from_center, to_center) = (centroid(from), centroid(to));
    // Sums of the products of the source (s) and target (t) coordinates about their centers.
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    let (mut txx, mut txy, mut tyx, mut tyy) = (0.0, 0.0, 0.0, 0.0);
    for (s, t) in from.iter().zip(to) {
        let (s, t) = (s.to_vec2() - from_center, t.to_vec2() - to_center);
        sxx += s.x * s.x;
        sxy += s.x * s.y;
        syy += s.y * s.y;
        txx += t.x * s.x;
        txy += t.x * s.y;
        tyx += t.y * s.x;
        tyy += t.y * s.y;
    }
    let det = sxx * syy - sxy * sxy;
    // Measured against each axis' own spread, so that a long, thin outline is not taken for a line.
    let [a, b, c, d] = if det > 1e-12 * sxx * syy {
        [(txx * syy - txy * sxy) / det, (tyx * syy - tyy * sxy) / det, (txy * sxx - txx * sxy) / det, (tyy * sxx - tyx * sxy) / det]
    } else {
        [1.0, 0.0, 0.0, 1.0]
    };
    let m = Affine::translate(to_center) * Affine::new([a, b, c, d, 0.0, 0.0]) * Affine::translate(-from_center);
    m.is_finite().then_some(m)
}

/// A polygon's sides, a star's points or an ellipse's anchors read from a file, clamped as the
/// tools clamp them.
fn de_sides<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::deserialize(d).map(|n| n.clamp(2, 1000))
}

fn four_anchors() -> u32 {
    4
}

fn is_four(n: &u32) -> bool {
    *n == 4
}

/// The start and end angles, in degrees, of the cut a shape gets when its own angles leave no gap.
pub const DEFAULT_CUT: (f64, f64) = (0.0, 270.0);

/// Returns whether the angles in degrees point in the same direction within tolerance.
pub fn spans_full_turn((start, end): (f64, f64)) -> bool {
    let gap = (end.rem_euclid(360.0) - start.rem_euclid(360.0)).abs();
    gap.min(360.0 - gap) < 1e-9
}

/// Parse an [`EllipseMode`] from a command or tool option string (`"slice"`/`"pie"`, `"arc"`/`"open"`,
/// `"chord"`, `"whole"`/`"full"`/`"closed"`).
pub fn parse_arc_mode(s: &str) -> Option<EllipseMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "slice" | "pie" => Some(EllipseMode::Slice),
        "arc" | "open" => Some(EllipseMode::Arc),
        "chord" => Some(EllipseMode::Chord),
        "whole" | "full" | "closed" => Some(EllipseMode::Whole),
        _ => None,
    }
}

/// Canonical string name for an [`EllipseMode`].
pub fn arc_mode_str(m: EllipseMode) -> &'static str {
    match m {
        EllipseMode::Slice => "slice",
        EllipseMode::Arc => "arc",
        EllipseMode::Chord => "chord",
        EllipseMode::Whole => "whole",
    }
}

/// Customizable shape state for rectangles, ellipses, polygons, stars, spirals and 3D boxes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "camelCase")]
pub enum CustomShape {
    Rectangle {
        w: f64,
        h: f64,
        radii: [f64; 4],
        #[serde(default)]
        kinds: [CornerKind; 4],
        #[serde(default)]
        radii_relative: bool,
        xf: Affine,
        #[serde(default = "default_pie")]
        pie: (f64, f64),
        #[serde(default = "whole_mode")]
        arc_mode: EllipseMode,
    },
    Ellipse {
        w: f64,
        h: f64,
        #[serde(default = "default_pie")]
        pie: (f64, f64),
        #[serde(default)]
        arc_mode: EllipseMode,
        xf: Affine,
        /// Anchors on the outline, 2–1000, as on [`LiveShape::Ellipse`]; a file's count is clamped
        /// when read.
        #[serde(default = "four_anchors", skip_serializing_if = "is_four", deserialize_with = "de_sides")]
        anchors: u32,
    },
    Polygon {
        radius: f64,
        /// Sides, or a star's points: 2–1000, as the Polygon and Star tools give them; a file's
        /// count is clamped when read.
        #[serde(deserialize_with = "de_sides")]
        sides: u32,
        xf: Affine,
        #[serde(default)]
        radii: Vec<f64>,
        #[serde(default)]
        kinds: Vec<CornerKind>,
        #[serde(default)]
        radii_relative: bool,
        #[serde(default)]
        spoke_ratio: Option<f64>,
        /// A polygon's ratio from when it was a star, which it takes again when it is made a star
        /// without a new ratio. `None` on a star.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        star_ratio: Option<f64>,
        #[serde(default)]
        rounded: f64,
        #[serde(default)]
        randomized: f64,
        #[serde(default = "default_pie")]
        pie: (f64, f64),
        #[serde(default = "whole_mode")]
        arc_mode: EllipseMode,
    },
    Spiral {
        center: Point,
        radius: f64,
        turns: f64,
        divergence: f64,
        inner_radius: f64,
        clockwise: bool,
        /// Maps the spiral about `center` into the document; the identity (not written) as drawn.
        #[serde(default, skip_serializing_if = "is_identity")]
        xf: Affine,
    },
    Box3d {
        w: f64,
        h: f64,
        angle_x: f64,
        angle_y: f64,
        angle_z: f64,
        parallel_x: bool,
        parallel_y: bool,
        parallel_z: bool,
        xf: Affine,
    },
}

/// A `w` by `h` rectangle at the origin with the stored `radii` cut into its corners.
fn rounded_in_own_space(w: f64, h: f64, radii: &[f64; 4], kinds: [CornerKind; 4], relative: bool) -> PathData {
    let rect = Rect::new(0.0, 0.0, w, h);
    let resolved = vectorcraft_doc::corners::resolve_stored_radii(&shapes::rectangle(rect), radii, relative);
    let r = std::array::from_fn(|i| resolved.get(i).copied().unwrap_or(0.0));
    shapes::rectangle_with_corners(rect, r, kinds)
}

impl CustomShape {
    /// Regenerate the path for this customizable shape in the document. Rectangle corners follow
    /// the live rectangle's rounding, with arc cuts made in the rectangle's own space.
    pub fn to_path(&self) -> PathData {
        match self {
            CustomShape::Rectangle { w, h, radii, kinds, radii_relative, xf, pie, arc_mode } => {
                let live = LiveShape::Rectangle { w: *w, h: *h, radii: *radii, kinds: *kinds, radii_relative: *radii_relative, xf: *xf };
                if *arc_mode == EllipseMode::Whole {
                    return live.to_path();
                }
                // A sheared rectangle's corners are cut in the document; the arc is still cut in
                // the rectangle's own space, so the pie angles keep their meaning.
                let rect_path = if live.sheared_rectangle_outline().is_some() {
                    live.to_path().transformed(xf.inverse())
                } else {
                    rounded_in_own_space(*w, *h, radii, *kinds, *radii_relative)
                };
                let cut = shapes::apply_shape_arc(rect_path, Point::new(*w / 2.0, *h / 2.0), pie.0, pie.1, *arc_mode);
                cut.transformed(*xf)
            }
            CustomShape::Ellipse { w, h, pie, arc_mode, xf, anchors } => {
                ellipse_arc_with_anchors(Rect::new(0.0, 0.0, *w, *h), pie.0, pie.1, *arc_mode, *anchors).transformed(*xf)
            }
            CustomShape::Polygon { radius, sides, xf, radii, kinds, radii_relative, spoke_ratio, rounded, randomized, pie, arc_mode, .. } => {
                let raw = match spoke_ratio {
                    Some(ratio) => {
                        // Any ratio a live star takes (0 to 1) draws as it is.
                        let r2 = *radius * if ratio.is_finite() { ratio.clamp(0.0, 1.0) } else { 0.01 };
                        shapes::star_configured(Point::ZERO, *radius, r2, *sides, 0.0, *rounded, *randomized)
                    }
                    None => shapes::polygon_configured(Point::ZERO, *radius, *sides, 0.0, *rounded, *randomized),
                };
                let outline = raw.transformed(*xf);
                let cornered = if rounded.abs() < 1e-9 && !radii.is_empty() {
                    let resolved = vectorcraft_doc::corners::resolve_stored_radii(&outline, radii, *radii_relative);
                    cut_corners(&outline, &resolved, kinds).0
                } else {
                    outline
                };
                let center = *xf * Point::ZERO;
                shapes::apply_shape_arc(cornered, center, pie.0, pie.1, *arc_mode)
            }
            CustomShape::Spiral { center, radius, turns, divergence, inner_radius, clockwise, xf } => {
                shapes::spiral_configured(*center, *radius, *turns, *divergence, *inner_radius, *clockwise).transformed(*xf)
            }
            CustomShape::Box3d { w, h, angle_x, angle_y, angle_z, parallel_x, parallel_y, parallel_z, xf } => {
                shapes::box3d(Rect::new(0.0, 0.0, *w, *h), *angle_x, *angle_y, *angle_z, *parallel_x, *parallel_y, *parallel_z).transformed(*xf)
            }
        }
    }

    /// The path an older version drew for a sheared rectangle cut to an arc: its corners were
    /// rounded before the shear, so they came out elliptical. `None` for any other shape.
    pub fn elliptical_path(&self) -> Option<PathData> {
        let CustomShape::Rectangle { w, h, radii, kinds, radii_relative, xf, pie, arc_mode } = self else { return None };
        let live = LiveShape::Rectangle { w: *w, h: *h, radii: *radii, kinds: *kinds, radii_relative: *radii_relative, xf: *xf };
        if *arc_mode == EllipseMode::Whole || live.sheared_rectangle_outline().is_none() {
            return None;
        }
        let rounded = rounded_in_own_space(*w, *h, radii, *kinds, *radii_relative);
        Some(shapes::apply_shape_arc(rounded, Point::new(*w / 2.0, *h / 2.0), pie.0, pie.1, *arc_mode).transformed(*xf))
    }

    /// The largest radius each corner of a rectangle takes whatever the others' radii are
    /// (`Corner::max_radius`), in the document, and the document length of a stored absolute
    /// radius of 1 (the transform's mean scale).
    fn corner_room(&self) -> Option<([f64; 4], f64)> {
        let CustomShape::Rectangle { w, h, xf, .. } = self else { return None };
        // A unit radius folds to the scale that moves into the size.
        let live = LiveShape::Rectangle { w: *w, h: *h, radii: [1.0; 4], kinds: Default::default(), radii_relative: false, xf: *xf }.folded();
        let LiveShape::Rectangle { w, h, radii: [folded, ..], .. } = live else { return None };
        let (outline, scale) = live.sheared_rectangle_outline().unwrap_or_else(|| (shapes::rectangle(Rect::new(0.0, 0.0, w, h)), folded));
        let mut room = [0.0; 4];
        for c in path_corners(&outline) {
            if let Some(slot) = room.get_mut(c.index) {
                *slot = c.max_radius();
            }
        }
        Some((room, scale))
    }

    /// A rectangle's corner radii ([tl, tr, br, bl]) as document lengths, also where they are stored
    /// as fractions or the rectangle is sheared. `None` for other shapes.
    pub fn corner_lengths(&self) -> Option<[f64; 4]> {
        let CustomShape::Rectangle { radii, radii_relative, .. } = self else { return None };
        let (room, scale) = self.corner_room()?;
        Some(std::array::from_fn(|i| if *radii_relative { radii[i].clamp(0.0, 1.0) * room[i] } else { radii[i] * scale }))
    }

    /// Set a rectangle's corner radii ([tl, tr, br, bl]) from document lengths, each brought
    /// between 0 and the largest that leaves its neighbors as much room: half the shorter side at
    /// a right angle. They stay fractions of that radius where the rectangle stores them so. A
    /// corner given the length it has keeps its stored radius, also one drawn larger beside square
    /// corners. A scale in the transform moves into the size, so the corners are circular. Other
    /// shapes stay as they are.
    pub fn set_corner_lengths(&mut self, lengths: [f64; 4]) {
        if let CustomShape::Rectangle { w, h, radii, kinds, radii_relative, xf, .. } = self {
            let mut live = LiveShape::Rectangle { w: *w, h: *h, radii: *radii, kinds: *kinds, radii_relative: *radii_relative, xf: *xf };
            if live.fold_scale()
                && let LiveShape::Rectangle { w: w2, h: h2, radii: radii2, xf: xf2, .. } = live
            {
                (*w, *h, *radii, *xf) = (w2, h2, radii2, xf2);
            }
        }
        let (Some((room, scale)), Some(now)) = (self.corner_room(), self.corner_lengths()) else { return };
        let CustomShape::Rectangle { radii, radii_relative, .. } = self else { return };
        for (((slot, length), now), room) in radii.iter_mut().zip(lengths).zip(now).zip(room) {
            // A rounding difference is no change.
            if (length - now).abs() <= 1e-12 * length.abs() {
                continue;
            }
            let length = length.max(0.0).min(room);
            *slot = match *radii_relative {
                true if room > 1e-12 => length / room,
                true => 0.0,
                false => length / scale,
            };
        }
    }

    /// Standard [`LiveShape`] representation when the shape is in a state that `LiveShape` natively
    /// models (so Live Corners and Pie widgets work on it directly).
    pub fn to_live_shape(&self) -> Option<LiveShape> {
        match self {
            CustomShape::Rectangle { w, h, radii, kinds, radii_relative, xf, arc_mode, .. } if *arc_mode == EllipseMode::Whole => {
                Some(LiveShape::Rectangle { w: *w, h: *h, radii: *radii, kinds: *kinds, radii_relative: *radii_relative, xf: *xf })
            }
            CustomShape::Ellipse { w, h, pie, arc_mode, xf, anchors } if matches!(arc_mode, EllipseMode::Whole | EllipseMode::Slice) => {
                let p = if *arc_mode == EllipseMode::Whole { (0.0, 360.0) } else { *pie };
                Some(LiveShape::Ellipse { w: *w, h: *h, pie: p, xf: *xf, anchors: *anchors })
            }
            CustomShape::Polygon { radius, sides, xf, radii, kinds, radii_relative, spoke_ratio, rounded, randomized, arc_mode, .. }
                if spoke_ratio.is_none() && rounded.abs() < 1e-9 && randomized.abs() < 1e-9 && *arc_mode == EllipseMode::Whole =>
            {
                Some(LiveShape::Polygon {
                    radius: *radius,
                    sides: (*sides).clamp(3, 1000),
                    xf: *xf,
                    radii: radii.clone(),
                    kinds: kinds.clone(),
                    radii_relative: *radii_relative,
                })
            }
            CustomShape::Polygon {
                radius, sides, xf, radii, kinds, radii_relative, spoke_ratio: Some(ratio), rounded, randomized, arc_mode, ..
            } if (0.0..=1.0).contains(ratio) && rounded.abs() < 1e-9 && randomized.abs() < 1e-9 && *arc_mode == EllipseMode::Whole => {
                Some(LiveShape::Star {
                    r1: *radius,
                    r2: *radius * ratio,
                    points: (*sides).clamp(2, 1000),
                    xf: *xf,
                    radii: radii.clone(),
                    kinds: kinds.clone(),
                    radii_relative: *radii_relative,
                })
            }
            _ => None,
        }
    }

    /// Whether this shape uses extended add-on parameters beyond what `LiveShape` stores on its own.
    pub fn needs_extra_storage(&self) -> bool {
        // Keep the mode of a cut shape even at the default angles. A whole shape keeps angles
        // set for a later cut only when they differ from the defaults.
        let arc = match self {
            CustomShape::Rectangle { pie, arc_mode, .. }
            | CustomShape::Ellipse { pie, arc_mode, .. }
            | CustomShape::Polygon { pie, arc_mode, .. } => *arc_mode != EllipseMode::Whole || *pie != (0.0, 360.0),
            _ => false,
        };
        // A polygon's `LiveShape` keeps no star ratio either.
        let star_ratio = matches!(self, CustomShape::Polygon { star_ratio: Some(_), .. });
        self.to_live_shape().is_none() || arc || star_ratio
    }

    /// Write this shape's regenerated path, `LiveShape` (if standard) and `vc-shape-tools` attribute
    /// entry onto path node `n`.
    pub fn write_to_node(&self, n: &mut Node) {
        let new_path = self.to_path();
        let new_live = self.to_live_shape().map(Box::new);
        if let NodeKind::Path { path, live, .. } = &mut n.kind {
            *path = new_path;
            *live = new_live;
        }
        if self.needs_extra_storage() {
            if let Ok(entry) = serde_json::to_string(self) {
                n.edit_attrs(|a| match a.data.iter_mut().find(|(k, _)| k == KEY) {
                    Some(e) => e.1 = entry,
                    None => a.data.push((KEY.into(), entry)),
                });
            }
        } else {
            n.edit_attrs(|a| a.data.retain(|(k, _)| k != KEY));
        }
    }

    /// This shape, whose outline is `drawn`, moved by `m`. A rectangle's scale goes into its size,
    /// and absolute corner radii scale by the mean scale, as [`LiveShape::transform`] does it, while
    /// that draws the same outline. Otherwise `m` goes into the transform, so that corners it
    /// stretches stay stretched; a skewed shape's corners are drawn round, as a live shape's are.
    fn moved(&self, drawn: &PathData, m: Affine) -> Self {
        let out = self.moved_live(m);
        if same_outline(drawn, &out.to_path(), m, same_tolerance(drawn)) {
            return out;
        }
        let mut out = self.clone();
        match &mut out {
            CustomShape::Rectangle { xf, .. }
            | CustomShape::Polygon { xf, .. }
            | CustomShape::Ellipse { xf, .. }
            | CustomShape::Spiral { xf, .. }
            | CustomShape::Box3d { xf, .. } => *xf = m * *xf,
        }
        out
    }

    /// This shape moved by `m` as [`LiveShape::transform`] moves a live shape.
    fn moved_live(&self, m: Affine) -> Self {
        let mut out = self.clone();
        match &mut out {
            CustomShape::Rectangle { w, h, radii, radii_relative, xf, .. } => {
                let mut live =
                    LiveShape::Rectangle { w: *w, h: *h, radii: *radii, kinds: Default::default(), radii_relative: *radii_relative, xf: *xf };
                live.transform(m);
                if let LiveShape::Rectangle { w: w2, h: h2, radii: radii2, xf: xf2, .. } = live {
                    (*w, *h, *radii, *xf) = (w2, h2, radii2, xf2);
                }
            }
            CustomShape::Polygon { radius, sides, radii, radii_relative, xf, .. } => {
                let mut live = LiveShape::Polygon {
                    radius: *radius,
                    sides: *sides,
                    xf: *xf,
                    radii: std::mem::take(radii),
                    kinds: vec![],
                    radii_relative: *radii_relative,
                };
                live.transform(m);
                if let LiveShape::Polygon { radii: radii2, xf: xf2, .. } = live {
                    (*radii, *xf) = (radii2, xf2);
                }
            }
            CustomShape::Ellipse { xf, .. } | CustomShape::Spiral { xf, .. } | CustomShape::Box3d { xf, .. } => *xf = m * *xf,
        }
        out
    }

    /// This stored shape where `outline` draws it: `outline` is the shape's own outline, or the one
    /// an older version drew ([`CustomShape::elliptical_path`]), moved, turned, scaled, skewed or
    /// mirrored ([`fit_affine`]). `None` when an anchor or handle was edited. `snapped` allows for
    /// the moves of the outline's segments onto the pixel grid.
    fn placed_on(&self, outline: &PathData, snapped: bool) -> Option<Self> {
        let drawn = self.to_path();
        if same_outline(&drawn, outline, Affine::IDENTITY, same_tolerance(outline)) {
            return Some(self.clone());
        }
        let to = control_points(outline);
        // Each outline with the move alone and the affine map that take it nearest to `outline`.
        let fits: Vec<(PathData, [Affine; 2])> = [Some(drawn), self.elliptical_path()]
            .into_iter()
            .flatten()
            .filter_map(|drawn| {
                let from = control_points(&drawn);
                let fit = fit_affine(&from, &to)?;
                Some((drawn, [Affine::translate(centroid(&to) - centroid(&from)), fit]))
            })
            .collect();
        for (drawn, [_, fit]) in &fits {
            if same_outline(drawn, outline, *fit, same_tolerance(outline)) {
                return Some(self.moved(drawn, *fit));
            }
        }
        if !snapped {
            return None;
        }
        // A move alone first, so that snapping leaves the shape's own angles as they are.
        fits.iter().find_map(|(drawn, maps)| {
            let m = maps.iter().find(|m| same_outline(drawn, outline, **m, snap_tolerance(**m)))?;
            Some(self.moved(drawn, *m))
        })
    }

    /// Whether `n`, which this shape was read from, draws a rectangle cut to an arc with stretched
    /// corners: those an older version drew ([`CustomShape::elliptical_path`]), or the corners of a
    /// rectangle that was skewed, scaled or made upright again after it was cut.
    /// [`CustomShape::to_path`] cuts them round.
    pub fn has_stretched_corners(&self, n: &Node) -> bool {
        if !matches!(self, CustomShape::Rectangle { arc_mode, .. } if *arc_mode != EllipseMode::Whole) {
            return false;
        }
        let Some(path) = n.path_data() else { return false };
        // The moves of a snap to the pixel grid are no stretch.
        let tolerance = if Self::is_snapped(n, Self::stored(n).as_ref()) { SNAP_TOLERANCE } else { same_tolerance(path) };
        !same_outline(&self.to_path(), path, Affine::IDENTITY, tolerance)
    }

    /// Whether a snap to the pixel grid can have moved the outline that `stored` drew on `n`. An
    /// earlier version stored no note of a snap, so a pixel-aligned object counts as snapped.
    fn is_snapped(n: &Node, stored: Option<&Stored>) -> bool {
        n.extras().pixel_aligned || stored.is_some_and(|s| s.snapped)
    }

    /// The outline of `n` that its stored shape drew: its path, or the one its Live Corners are cut
    /// from. `None` when `n` is not a path or has another live shape, which is read instead.
    fn drawn_outline(n: &Node) -> Option<&PathData> {
        match &n.kind {
            NodeKind::Path { path, live: None, .. } => Some(path),
            NodeKind::Path { live: Some(live), .. } => match live.as_ref() {
                LiveShape::Path { base, .. } => Some(base),
                _ => None,
            },
            _ => None,
        }
    }

    /// Note that a snap to the pixel grid moved segments of `n`, so that its stored shape is read
    /// from the snapped outline too ([`CustomShape::read`]). A snap that leaves the outline as the
    /// shape draws it is not noted.
    pub fn outline_snapped(n: &mut Node) {
        let Some(stored) = Self::stored(n).filter(|s| !s.snapped) else { return };
        if Self::drawn_outline(n).is_none_or(|outline| stored.shape.placed_on(outline, false).is_some()) {
            return;
        }
        if let Ok(text) = serde_json::to_string(&Stored { snapped: true, ..stored }) {
            n.edit_attrs(|a| {
                if let Some(e) = a.data.iter_mut().find(|(k, _)| k == KEY) {
                    e.1 = text;
                }
            });
        }
    }

    /// The stored shape of `n`, when its `vc-shape-tools` entry holds one.
    fn stored(n: &Node) -> Option<Stored> {
        Self::entry(n).filter(|text| text.len() <= MAX_STORED).and_then(|text| serde_json::from_str(text).ok())
    }

    /// The text of `n`'s `vc-shape-tools` entry.
    fn entry(n: &Node) -> Option<&str> {
        n.extras().attrs.as_deref().and_then(|a| a.data.iter().find(|(k, _)| k == KEY)).map(|(_, text)| text.as_str())
    }

    /// Read a [`CustomShape`] from `n`: either from its `vc-shape-tools` attribute entry (synced with
    /// `LiveShape` if both exist), from its `LiveShape`, or by detecting a star path when it has neither.
    /// An entry without a `LiveShape` is read only while the path is still the outline it drew,
    /// and it gives the shape where that outline is now.
    pub fn read(n: &Node) -> Option<Self> {
        Self::read_shape(n, true)
    }

    fn read_shape(n: &Node, detect_star: bool) -> Option<Self> {
        let NodeKind::Path { path, live, guide: false, .. } = &n.kind else { return None };
        let stored = Self::stored(n);
        let snapped = Self::is_snapped(n, stored.as_ref());
        match (stored.map(|s| s.shape), live.as_deref()) {
            // A stored shape that has a live shape was written with it, so without one the path
            // was expanded or edited and is not a shape any more, even when it still looks like a star.
            (Some(s), None) if s.to_live_shape().is_some() => None,
            (Some(s), None) => s.placed_on(path, snapped),
            // Live Corners keep the outline the shape drew, with its corners uncut.
            (Some(s), Some(LiveShape::Path { base, .. })) if s.to_live_shape().is_none() => s.placed_on(base, snapped),
            (stored_opt, Some(l)) => Self::from_live_shape(l, stored_opt),
            (None, None) if detect_star && Self::entry(n) != Some(EDITED) => Self::detect_star_from_path(path),
            (None, None) => None,
        }
    }

    /// [`CustomShape::read`] for a shape that `n` keeps as one: its live shape or its `vc-shape-tools` entry. A plain
    /// path that only looks like a star gives none.
    pub fn read_live(n: &Node) -> Option<Self> {
        Self::read_shape(n, false)
    }

    /// Forget the cut that the whole ellipse stored on `n` keeps, after the pie angles of its live shape are edited.
    pub fn forget_kept_cut(n: &mut Node) {
        if matches!(Self::stored(n), Some(Stored { shape: CustomShape::Ellipse { arc_mode: EllipseMode::Whole, .. }, .. })) {
            n.edit_attrs(|a| a.data.retain(|(k, _)| k != KEY));
        }
    }

    /// Note that the anchors of `n` are edited, before its live shape goes, so that its stored or
    /// live shape is not read any more. An edit can be as small as a snap to the pixel grid, or
    /// turn a triangle into its mirror image, which the outline alone does not show
    /// ([`CustomShape::read`]), and the outline of an edited live shape can still look like a star.
    pub fn anchors_edited(n: &mut Node) {
        match Self::entry(n) {
            Some(EDITED) => {}
            Some(_) => n.edit_attrs(|a| {
                if let Some(e) = a.data.iter_mut().find(|(k, _)| k == KEY) {
                    e.1 = EDITED.into();
                }
            }),
            None if Self::is_live(n) => n.edit_attrs(|a| a.data.push((KEY.into(), EDITED.into()))),
            None => {}
        }
    }

    /// Whether `n` is a live shape whose path is drawn from its numbers. A rectangle is one too: with
    /// an anchor added on each side, a square looks like a star
    /// ([`CustomShape::detect_star_from_path`]). Live Corners keep a path's own outline, and a line
    /// is open.
    fn is_live(n: &Node) -> bool {
        n.live_shape().is_some_and(|l| !matches!(l, LiveShape::Path { .. } | LiveShape::Line { .. }))
    }

    /// Give `n`, which takes the path of `from`, the stored shape of `from` too, or none when `from`
    /// has none.
    pub fn copy_stored(from: &Node, n: &mut Node) {
        let stored = Self::entry(from);
        if stored == Self::entry(n) {
            return;
        }
        n.edit_attrs(|a| {
            a.data.retain(|(k, _)| k != KEY);
            a.data.extend(stored.map(|text| (KEY.into(), text.into())));
        });
    }

    /// Whether `n` has the note of [`CustomShape::anchors_edited`] although its path is the one it
    /// had as `was`, before the edit. An anchor command ends a live shape even when it moves nothing,
    /// and one with Live Corners can keep the path while it changes the outline they are cut from.
    pub fn left_unchanged(was: &Node, n: &Node) -> bool {
        Self::entry(n) == Some(EDITED)
            && was.path_data() == n.path_data()
            && match Self::entry(was) {
                Some(text) => text != EDITED && n.live_shape().is_none_or(|l| was.live_shape() == Some(l)),
                None => Self::is_live(was),
            }
    }

    /// Take back the note on `n`, and the end of its live shape, when its path is
    /// [left unchanged](CustomShape::left_unchanged).
    pub fn restore_unchanged(was: &Node, n: &mut Node) {
        if !Self::left_unchanged(was, n) {
            return;
        }
        n.extras_mut().attrs.clone_from(&was.extras().attrs);
        if let (NodeKind::Path { live: was_live, .. }, NodeKind::Path { live, .. }) = (&was.kind, &mut n.kind) {
            live.clone_from(was_live);
        }
    }

    /// Read a [`CustomShape`] from `n`, or upgrade an open spiral path when spiral parameters are
    /// being configured. A path with a stored shape it no longer draws was edited and stays as it is.
    pub fn read_for_update(n: &Node, spiral_hint: bool) -> Option<Self> {
        if let Some(cs) = Self::read(n) {
            return Some(cs);
        }
        if spiral_hint
            && Self::entry(n).is_none()
            && let NodeKind::Path { path, live: None, guide: false, .. } = &n.kind
            && let Some(sp) = path.subpaths.first()
            && !sp.closed
            && sp.anchors.len() >= 3
            && let Some(last) = sp.anchors.last()
            && let Some(first) = sp.anchors.first()
        {
            let center = last.p;
            let radius = first.p.distance(center).max(1.0);
            return Some(CustomShape::Spiral {
                center,
                radius,
                turns: ((sp.anchors.len().saturating_sub(1)) as f64 / 4.0).max(0.25),
                divergence: 1.0,
                inner_radius: 0.0,
                clockwise: true,
                xf: Affine::IDENTITY,
            });
        }
        None
    }

    fn from_live_shape(l: &LiveShape, stored: Option<Self>) -> Option<Self> {
        match l.folded() {
            LiveShape::Rectangle { w, h, radii, kinds, radii_relative, xf } => {
                let (pie, arc_mode) = match stored {
                    Some(CustomShape::Rectangle { pie, arc_mode, .. }) => (pie, arc_mode),
                    _ => ((0.0, 360.0), EllipseMode::Whole),
                };
                Some(CustomShape::Rectangle { w, h, radii, kinds, radii_relative, xf, pie, arc_mode })
            }
            LiveShape::Ellipse { w, h, pie, xf, anchors } => {
                let span = (pie.1 - pie.0).rem_euclid(360.0);
                let default_mode = if span < 1e-9 || 360.0 - span < 1e-9 { EllipseMode::Whole } else { EllipseMode::Slice };
                let (pie, arc_mode) = match stored {
                    // A whole ellipse's `LiveShape` draws the full turn; its stored angles wait
                    // for another arc mode.
                    Some(CustomShape::Ellipse { arc_mode: EllipseMode::Whole, pie: angles, .. }) if default_mode != EllipseMode::Slice => {
                        (angles, EllipseMode::Whole)
                    }
                    Some(CustomShape::Ellipse { arc_mode, .. }) if default_mode != EllipseMode::Slice => (pie, arc_mode),
                    _ => (pie, default_mode),
                };
                Some(CustomShape::Ellipse { w, h, pie, arc_mode, xf, anchors })
            }
            LiveShape::Polygon { radius, sides, xf, radii, kinds, radii_relative } => {
                let (spoke_ratio, star_ratio, rounded, randomized, pie, arc_mode) = match stored {
                    Some(CustomShape::Polygon { spoke_ratio, star_ratio, rounded, randomized, pie, arc_mode, .. }) => {
                        (spoke_ratio, star_ratio.filter(|_| spoke_ratio.is_none()), rounded, randomized, pie, arc_mode)
                    }
                    _ => (None, None, 0.0, 0.0, (0.0, 360.0), EllipseMode::Whole),
                };
                Some(CustomShape::Polygon {
                    radius,
                    sides,
                    xf,
                    radii,
                    kinds,
                    radii_relative,
                    spoke_ratio,
                    star_ratio,
                    rounded,
                    randomized,
                    pie,
                    arc_mode,
                })
            }
            LiveShape::Star { r1, r2, points, xf, radii, kinds, radii_relative } => {
                let (rounded, randomized, pie, arc_mode) = match stored {
                    Some(CustomShape::Polygon { rounded, randomized, pie, arc_mode, .. }) => (rounded, randomized, pie, arc_mode),
                    _ => (0.0, 0.0, (0.0, 360.0), EllipseMode::Whole),
                };
                let spoke_ratio = Some(if r1 > 0.0 { r2 / r1 } else { 0.0 });
                Some(CustomShape::Polygon {
                    radius: r1,
                    sides: points,
                    xf,
                    radii,
                    kinds,
                    radii_relative,
                    spoke_ratio,
                    star_ratio: None,
                    rounded,
                    randomized,
                    pie,
                    arc_mode,
                })
            }
            // No stored shape draws a line, and `read` places one under Live Corners itself.
            LiveShape::Line { .. } | LiveShape::Path { .. } => None,
        }
    }

    /// Detect a regular star path (even vertex count ≥ 6 with alternating outer/inner radii around
    /// its centroid) so plain stars created by `shape.star` can be customized live.
    pub fn detect_star_from_path(path: &PathData) -> Option<Self> {
        let sp = path.subpaths.first()?;
        let n = sp.anchors.len();
        if path.subpaths.len() != 1 || !sp.closed || n < 6 || !n.is_multiple_of(2) {
            return None;
        }
        let mut cx = 0.0;
        let mut cy = 0.0;
        for a in &sp.anchors {
            cx += a.p.x;
            cy += a.p.y;
        }
        let center = Point::new(cx / (n as f64), cy / (n as f64));
        let r0 = sp.anchors.first()?.p.distance(center);
        let r1 = sp.anchors.get(1)?.p.distance(center);
        let (r_outer, r_inner) = if r0 >= r1 { (r0, r1) } else { (r1, r0) };
        if r_outer <= 1e-3 || (r_outer - r_inner).abs() <= 1e-3 * r_outer {
            return None;
        }
        for (i, a) in sp.anchors.iter().enumerate() {
            let d = a.p.distance(center);
            let target = if i % 2 == 0 { r0 } else { r1 };
            if (d - target).abs() > 0.15 * r_outer {
                return None;
            }
        }
        let ratio = (r_inner / r_outer).clamp(0.01, 1.0);
        let first = sp.anchors.first()?.p - center;
        let rot = first.y.atan2(first.x) + std::f64::consts::FRAC_PI_2;
        Some(CustomShape::Polygon {
            radius: r_outer,
            sides: (n / 2) as u32,
            xf: Affine::translate((center.x, center.y)) * Affine::rotate(rot),
            radii: vec![],
            kinds: vec![],
            radii_relative: false,
            spoke_ratio: Some(ratio),
            star_ratio: None,
            rounded: 0.0,
            randomized: 0.0,
            pie: (0.0, 360.0),
            arc_mode: EllipseMode::Whole,
        })
    }
}

/// The customizable shapes & rotatable 3D Box add-on tool (`box3d`).
pub struct Box3dTool {
    start: Option<Point>,
    last: Point,
    /// Where the pointer is before snapping: the label shows beside it.
    raw: Point,
    mods: Mods,
    began: bool,
    pub shape: &'static str,
    pub corner_radius: f64,
    pub corner_radii: [f64; 4],
    pub corner_symmetry: bool,
    pub arc_start: f64,
    pub arc_end: f64,
    pub arc_mode: &'static str,
    pub sides: u32,
    pub points: u32,
    pub poly_is_star: bool,
    pub star_ratio: f64,
    pub rounded: f64,
    pub randomized: f64,
    pub turns: f64,
    pub divergence: f64,
    pub inner_radius: f64,
    pub clockwise: bool,
    pub angle_x: f64,
    pub angle_y: f64,
    pub angle_z: f64,
    pub parallel_x: bool,
    pub parallel_y: bool,
    pub parallel_z: bool,
    snap: DrawSnap,
}

impl Default for Box3dTool {
    fn default() -> Self {
        Self {
            start: None,
            last: Point::ZERO,
            raw: Point::ZERO,
            mods: Mods::default(),
            began: false,
            shape: "box3d",
            corner_radius: 12.0,
            corner_radii: [12.0; 4],
            corner_symmetry: true,
            arc_start: 0.0,
            arc_end: 0.0,
            arc_mode: "whole",
            sides: 6,
            points: 5,
            poly_is_star: false,
            star_ratio: 0.5,
            rounded: 0.0,
            randomized: 0.0,
            turns: 3.0,
            divergence: 1.0,
            inner_radius: 0.0,
            clockwise: true,
            angle_x: 30.0,
            angle_y: 35.0,
            angle_z: 0.0,
            parallel_x: true,
            parallel_y: true,
            parallel_z: true,
            snap: DrawSnap::default(),
        }
    }
}

impl Box3dTool {
    /// Builds the drawing command and its parameters from the drag and the current tool options.
    pub fn command_at(&self, start: Point, p: Point, m: Mods, base: f64) -> (String, Value) {
        let mut out = match self.shape {
            "rectangle" => {
                let mut v = box_params(start, p, m, base);
                if self.corner_symmetry {
                    v["radius"] = json!(self.corner_radius);
                } else {
                    v["radii"] = json!(self.corner_radii);
                }
                ("addon.shapes.rectangle".into(), v)
            }
            "ellipse" => {
                let v = box_params(start, p, m, base);
                ("addon.shapes.ellipse".into(), v)
            }
            "polygon" | "star" => {
                let d = p - start;
                let r = d.hypot().max(0.01);
                let rot = if m.shift { craft_geom::constrain_rotation(base).unwrap_or(0.0) } else { (d.atan2().to_degrees() + 90.0) % 360.0 };
                let is_star = self.shape == "star" || self.poly_is_star;
                let count = if is_star { self.points } else { self.sides };
                let mut v = if is_star {
                    json!({
                        "cx": start.x,
                        "cy": start.y,
                        "radius1": r,
                        "radius2": r * self.star_ratio,
                        "points": count,
                        "rotation": rot,
                    })
                } else {
                    json!({
                        "cx": start.x,
                        "cy": start.y,
                        "radius": r,
                        "sides": count,
                        "rotation": rot,
                    })
                };
                if self.rounded.abs() > 1e-6 {
                    v["rounded"] = json!(self.rounded);
                }
                if self.randomized.abs() > 1e-6 {
                    v["randomized"] = json!(self.randomized);
                }
                (if is_star { "addon.shapes.star" } else { "addon.shapes.polygon" }.into(), v)
            }
            "spiral" => {
                let r = p.distance(start).max(0.01);
                (
                    "addon.shapes.spiral".into(),
                    json!({
                        "cx": start.x,
                        "cy": start.y,
                        "radius": r,
                        "turns": self.turns,
                        "divergence": self.divergence,
                        "innerRadius": self.inner_radius,
                        "clockwise": self.clockwise,
                    }),
                )
            }
            _ => {
                let mut v = box_params(start, p, m, base);
                v["angleX"] = json!(self.angle_x);
                v["angleY"] = json!(self.angle_y);
                v["angleZ"] = json!(self.angle_z);
                v["parallelX"] = json!(self.parallel_x);
                v["parallelY"] = json!(self.parallel_y);
                v["parallelZ"] = json!(self.parallel_z);
                return ("addon.shapes.box3d".into(), v);
            }
        };
        if matches!(self.shape, "rectangle" | "ellipse" | "polygon" | "star")
            && (self.arc_mode != "whole" || !spans_full_turn((self.arc_start, self.arc_end)))
        {
            out.1["startAngle"] = json!(self.arc_start);
            out.1["endAngle"] = json!(self.arc_end);
            out.1["arcMode"] = json!(self.arc_mode);
        }
        out
    }

    fn undo_label(&self) -> &'static str {
        match self.shape {
            "rectangle" => "Rounded Rectangle",
            "ellipse" => "Ellipse",
            "polygon" => "Polygon",
            "star" => "Star",
            "spiral" => "Spiral",
            _ => "3D Box",
        }
    }
}

impl Tool for Box3dTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        self.snap.hover_object(cx, p)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.start.is_none() {
            self.snap.clear();
        }
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Move => {
                self.snap.hover(cx, ev.pos, &[], None);
                vec![]
            }
            PointerKind::Down => {
                let p = self.snap.press(cx, ev.pos, &[], None);
                self.start = Some(p);
                self.last = ev.pos;
                self.began = false;
                vec![]
            }
            PointerKind::Drag => {
                let Some(mut s) = self.start else { return vec![] };
                let radial = matches!(self.shape, "polygon" | "star" | "spiral");
                let leave = (!radial).then(|| Leave::diagonal(s, ev.mods.shift && craft_geom::constrain_axes(cx.constrain_angle).is_none()));
                self.raw = ev.pos;
                let pos = self.snap.drag(cx, ev.pos, leave.as_ref());
                let ev = &PointerEvent { pos, ..*ev };
                space_moves(&mut s, &mut self.last, ev, self.began);
                self.start = Some(s);
                self.mods = ev.mods;
                let mut out = vec![];
                if !self.began {
                    if ev.pos.distance(s) < cx.tol(2.0) {
                        return out;
                    }
                    self.began = true;
                    out.push(Action::Begin(self.undo_label().into()));
                }
                let (c, v) = self.command_at(s, ev.pos, ev.mods, cx.constrain_angle);
                out.push(Action::Preview(c, v));
                out
            }
            PointerKind::Up => {
                let Some(s) = self.start.take() else { return vec![] };
                self.snap.clear();
                if self.began {
                    self.began = false;
                    vec![Action::Commit]
                } else {
                    let (c, v) = self.command_at(s, s + Vec2::new(100.0, 100.0), ev.mods, cx.constrain_angle);
                    vec![Action::Begin(self.undo_label().into()), Action::Preview(c, v), Action::Commit]
                }
            }
            _ => vec![],
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        let Some(s) = self.start.filter(|_| self.began) else { return vec![] };
        let changed = match (self.shape, key) {
            ("polygon", ToolKey::Up) => {
                self.sides = (self.sides + 1).min(1000);
                true
            }
            ("polygon", ToolKey::Down) => {
                self.sides = self.sides.saturating_sub(1).max(3);
                true
            }
            ("star", ToolKey::Up) => {
                self.points = (self.points + 1).min(1000);
                true
            }
            ("star", ToolKey::Down) => {
                self.points = self.points.saturating_sub(1).max(3);
                true
            }
            (_, ToolKey::Up) => {
                self.angle_x = (self.angle_x + 5.0).clamp(-180.0, 180.0);
                true
            }
            (_, ToolKey::Down) => {
                self.angle_x = (self.angle_x - 5.0).clamp(-180.0, 180.0);
                true
            }
            (_, ToolKey::Right) => {
                self.angle_y = (self.angle_y + 5.0).clamp(-180.0, 180.0);
                true
            }
            (_, ToolKey::Left) => {
                self.angle_y = (self.angle_y - 5.0).clamp(-180.0, 180.0);
                true
            }
            _ => false,
        };
        if changed {
            let (c, v) = self.command_at(s, self.last, self.mods, cx.constrain_angle);
            vec![Action::Preview(c, v)]
        } else if key == ToolKey::Escape {
            self.start = None;
            self.began = false;
            self.snap.clear();
            vec![Action::Cancel]
        } else {
            vec![]
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = self.snap.guides().to_vec();
        if let Some(s) = self.start.filter(|_| self.began && cx.measurement_labels) {
            let p = past_mark(cx, self.raw);
            let (r, _) = turned_box(s, self.last, self.mods, cx.constrain_angle);
            o.push(Overlay::Measure { p, text: cx.size_label(r.width(), r.height()) });
        }
        o
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Crosshair
    }

    fn options(&self) -> Value {
        json!({
            "shape": self.shape,
            "cornerRadius": self.corner_radius,
            "cornerRadii": self.corner_radii,
            "cornerSymmetry": self.corner_symmetry,
            "arcStart": self.arc_start,
            "arcEnd": self.arc_end,
            "arcMode": self.arc_mode,
            "sides": self.sides,
            "points": self.points,
            "polyIsStar": self.poly_is_star,
            "starRatio": self.star_ratio,
            "rounded": self.rounded,
            "randomized": self.randomized,
            "turns": self.turns,
            "divergence": self.divergence,
            "innerRadius": self.inner_radius,
            "clockwise": self.clockwise,
            "angleX": self.angle_x,
            "angleY": self.angle_y,
            "angleZ": self.angle_z,
            "parallelX": self.parallel_x,
            "parallelY": self.parallel_y,
            "parallelZ": self.parallel_z,
        })
    }

    fn set_option(&mut self, key: &str, v: &Value) {
        let finite = v.as_f64().filter(|n| n.is_finite());
        match key {
            "shape" => {
                if let Some(s) = v.as_str() {
                    self.shape = match s {
                        "rectangle" => "rectangle",
                        "ellipse" => "ellipse",
                        "polygon" => "polygon",
                        "star" => "star",
                        "spiral" => "spiral",
                        _ => "box3d",
                    };
                }
            }
            "cornerRadius" => {
                self.corner_radius = finite.unwrap_or(self.corner_radius).clamp(0.0, crate::shape::MAX_CORNER_RADIUS);
                if self.corner_symmetry {
                    self.corner_radii = [self.corner_radius; 4];
                }
            }
            "cornerSymmetry" => {
                self.corner_symmetry = v.as_bool().unwrap_or(self.corner_symmetry);
                if self.corner_symmetry {
                    self.corner_radii = [self.corner_radius; 4];
                }
            }
            "cornerRadii" => {
                if let Some(arr) = v.as_array()
                    && arr.len() == 4
                {
                    for (i, item) in arr.iter().enumerate() {
                        if let Some(r) = item.as_f64().filter(|n| n.is_finite()) {
                            self.corner_radii[i] = r.clamp(0.0, crate::shape::MAX_CORNER_RADIUS);
                        }
                    }
                    self.corner_radius = self.corner_radii[0];
                }
            }
            "arcStart" => self.arc_start = finite.map_or(self.arc_start, |n| n.rem_euclid(360.0)),
            "arcEnd" => self.arc_end = finite.map_or(self.arc_end, |n| n.rem_euclid(360.0)),
            "arcMode" => {
                if let Some(s) = v.as_str() {
                    self.arc_mode = match s {
                        "pie" => "pie",
                        "chord" => "chord",
                        "arc" => "arc",
                        _ => "whole",
                    };
                }
            }
            "sides" => self.sides = v.as_u64().unwrap_or(6).clamp(3, 1000) as u32,
            "points" => self.points = v.as_u64().unwrap_or(5).clamp(3, 1000) as u32,
            "polyIsStar" => self.poly_is_star = v.as_bool().unwrap_or(self.poly_is_star),
            "starRatio" => self.star_ratio = finite.unwrap_or(self.star_ratio).clamp(0.01, 1.0),
            "rounded" => self.rounded = finite.unwrap_or(self.rounded).clamp(-10.0, 10.0),
            "randomized" => self.randomized = finite.unwrap_or(self.randomized).clamp(-10.0, 10.0),
            "turns" => self.turns = finite.unwrap_or(self.turns).clamp(0.01, 1024.0),
            "divergence" => self.divergence = finite.unwrap_or(self.divergence).clamp(0.0, 1000.0),
            "innerRadius" => self.inner_radius = finite.unwrap_or(self.inner_radius).clamp(0.0, 0.999),
            "clockwise" => self.clockwise = v.as_bool().unwrap_or(self.clockwise),
            "angleX" => self.angle_x = finite.unwrap_or(self.angle_x).clamp(-180.0, 180.0),
            "angleY" => self.angle_y = finite.unwrap_or(self.angle_y).clamp(-180.0, 180.0),
            "angleZ" => self.angle_z = finite.unwrap_or(self.angle_z).clamp(-180.0, 180.0),
            "parallelX" => self.parallel_x = v.as_bool().unwrap_or(self.parallel_x),
            "parallelY" => self.parallel_y = v.as_bool().unwrap_or(self.parallel_y),
            "parallelZ" => self.parallel_z = v.as_bool().unwrap_or(self.parallel_z),
            _ => {}
        }
    }

    /// The options within their ranges. Any finite arc angle is taken: it is kept from 0 to 360°.
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        use crate::option_check as c;
        let max_radius = crate::shape::MAX_CORNER_RADIUS;
        match key {
            "shape" => c::one_of(key, v, &["box3d", "rectangle", "ellipse", "polygon", "star", "spiral"]),
            "cornerRadius" => c::number(key, v, 0.0, max_radius),
            "cornerRadii" => {
                let radii = v.as_array().filter(|a| a.len() == 4);
                if radii.is_some_and(|a| a.iter().all(|r| r.as_f64().is_some_and(|r| r.is_finite() && (0.0..=max_radius).contains(&r)))) {
                    Ok(())
                } else {
                    Err(format!("`cornerRadii` must be four numbers from 0 to {max_radius}"))
                }
            }
            "arcStart" | "arcEnd" => c::finite(key, v),
            "arcMode" => c::one_of(key, v, &["whole", "pie", "chord", "arc"]),
            "sides" | "points" => c::whole(key, v, 3, 1000),
            "starRatio" => c::number(key, v, 0.01, 1.0),
            "rounded" | "randomized" => c::number(key, v, -10.0, 10.0),
            "turns" => c::number(key, v, 0.01, 1024.0),
            "divergence" => c::number(key, v, 0.0, 1000.0),
            "innerRadius" => c::number(key, v, 0.0, 0.999),
            "angleX" | "angleY" | "angleZ" => c::number(key, v, -180.0, 180.0),
            "cornerSymmetry" | "polyIsStar" | "clockwise" | "parallelX" | "parallelY" | "parallelZ" => c::boolean(key, v),
            _ => Err(c::unknown(key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_turn_compares_angles_modulo_360() {
        assert!(spans_full_turn((1e20, 280.0)));
        assert!(spans_full_turn((-90.0, 630.0)));
        assert!(!spans_full_turn((1e20, 281.0)));
    }

    #[test]
    fn a_recognizable_star_with_invalid_metadata_is_not_live() {
        let path = shapes::star(Point::new(50.0, 50.0), 40.0, 20.0, 5, 0.0);
        let mut node = Node::path(vectorcraft_doc::NodeId(1), path, Default::default());
        for text in ["{".into(), " ".repeat(MAX_STORED + 1)] {
            node.edit_attrs(|attrs| attrs.data = vec![(KEY.into(), text)]);
            assert!(matches!(CustomShape::read(&node), Some(CustomShape::Polygon { sides: 5, spoke_ratio: Some(_), .. })));
            assert_eq!(CustomShape::read_live(&node), None);
        }
    }

    #[test]
    fn idle_box_hover_guides_clear_when_leaving_canvas() {
        use crate::testutil::{cx, doc_with_rect, paint};
        use vectorcraft_doc::Selection;

        let (doc, _) = doc_with_rect();
        let selection = Selection::default();
        let paint = paint();
        let context = cx(&doc, &selection, &paint);
        let mut tool = Box3dTool::default();
        let hover = PointerEvent::new(PointerKind::Move, 98.0, 102.0);
        tool.pointer(&context, &hover);
        assert!(!tool.overlays(&context).is_empty());
        tool.hover_ended(&context);
        assert!(tool.overlays(&context).is_empty());
        tool.pointer(&context, &hover);
        assert!(!tool.overlays(&context).is_empty());
    }

    /// A whole shape is drawn with the angles the tool keeps for the next cut, and without any when they leave no gap.
    #[test]
    fn a_whole_shape_is_drawn_with_the_angles_of_the_tools_cut() {
        for (start, end, mode, kept) in
            [(0.0, 359.99995, "whole", true), (0.0, 200.0, "whole", true), (0.0, 360.0, "whole", false), (40.0, 40.0, "arc", true)]
        {
            let mut tool = Box3dTool::default();
            for (key, value) in [("shape", json!("ellipse")), ("arcStart", json!(start)), ("arcEnd", json!(end)), ("arcMode", json!(mode))] {
                tool.set_option(key, &value);
            }
            let (_, params) = tool.command_at(Point::ZERO, Point::new(80.0, 60.0), Mods::default(), 0.0);
            let drawn = kept.then(|| (json!(start), json!(end), json!(mode)));
            let got = params.get("arcMode").map(|mode| (params["startAngle"].clone(), params["endAngle"].clone(), mode.clone()));
            assert_eq!(got, drawn, "{mode} ({start}, {end})");
        }
    }

    #[test]
    fn customizing_a_sheared_live_rectangle_keeps_its_document_corners() {
        let live = LiveShape::Rectangle {
            w: 100.0,
            h: 80.0,
            radii: [10.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::new([2.0, 0.0, 1.0, 1.0, 0.0, 0.0]),
        };
        let custom = CustomShape::from_live_shape(&live, None).unwrap();
        assert_eq!(custom.to_path(), live.to_path());
    }

    #[test]
    fn slicing_a_sheared_rounded_rectangle_keeps_circular_corners() {
        use craft_geom::ParamCurve;

        let rectangle = CustomShape::Rectangle {
            w: 100.0,
            h: 80.0,
            radii: [10.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::new([2.0, 0.0, 1.0, 1.0, 0.0, 0.0]),
            pie: (0.0, 180.0),
            arc_mode: EllipseMode::Slice,
        };
        let path = rectangle.to_path();
        let mut arcs = 0;
        for sp in &path.subpaths {
            for i in (0..sp.segment_count()).filter(|i| !sp.segment_is_line(*i)) {
                let seg = sp.segment(i);
                let (a, b, c) = (seg.eval(0.0), seg.eval(0.5), seg.eval(1.0));
                let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
                let (a2, b2, c2) = (a.to_vec2().hypot2(), b.to_vec2().hypot2(), c.to_vec2().hypot2());
                let center = Point::new(
                    (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d,
                    (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d,
                );
                // 10 pt times the mean scale of the transform.
                let radius = 10.0 * 2f64.sqrt();
                for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let distance = seg.eval(t).distance(center);
                    assert!((distance - radius).abs() < 0.01 * radius, "segment {i} at {t}: {distance} vs {radius}");
                }
                arcs += 1;
            }
        }
        assert!(arcs > 0, "the slice retains rounded corners");
    }

    /// A sliced rectangle from a file can keep an uneven scale in its transform: its corners read
    /// as document lengths, and setting them draws what the rectangle without that scale draws.
    #[test]
    fn setting_corner_lengths_on_an_unevenly_scaled_rectangle_rounds_circular_corners() {
        let rectangle = |w: f64, xf: Affine, relative: bool, r: f64| CustomShape::Rectangle {
            w,
            h: 60.0,
            radii: [r; 4],
            kinds: Default::default(),
            radii_relative: relative,
            xf,
            pie: (0.0, 270.0),
            arc_mode: EllipseMode::Slice,
        };
        for relative in [false, true] {
            let mut scaled = rectangle(50.0, Affine::new([4.0, 0.0, 0.0, 1.0, 5.0, 6.0]), relative, 0.5);
            // Half the 60 pt side, or 0.5 times the mean scale.
            let asked = if relative { 15.0 } else { 1.0 };
            assert_eq!(scaled.corner_lengths(), Some([asked; 4]), "relative {relative}");
            scaled.set_corner_lengths([12.0; 4]);
            let even = rectangle(200.0, Affine::translate((5.0, 6.0)), false, 12.0);
            assert_eq!(scaled.corner_lengths(), Some([12.0; 4]), "relative {relative}");
            assert_eq!(scaled.to_path(), even.to_path(), "relative {relative}");
        }
    }

    /// A rectangle with no height has no corners to round, and other shapes have no corner lengths.
    #[test]
    fn corner_lengths_need_a_rectangle_with_corners() {
        let flat = |relative: bool| CustomShape::Rectangle {
            w: 50.0,
            h: 0.0,
            radii: [0.0; 4],
            kinds: Default::default(),
            radii_relative: relative,
            xf: Affine::IDENTITY,
            pie: (0.0, 360.0),
            arc_mode: EllipseMode::Whole,
        };
        for relative in [false, true] {
            let mut shape = flat(relative);
            shape.set_corner_lengths([5.0; 4]);
            assert_eq!(shape, flat(relative));
        }
        let mut polygon = read_back(None, 5);
        let before = polygon.clone();
        assert_eq!(polygon.corner_lengths(), None);
        polygon.set_corner_lengths([5.0; 4]);
        assert_eq!(polygon, before);
    }

    fn read_back(spoke_ratio: Option<f64>, sides: u64) -> CustomShape {
        let shape = CustomShape::Polygon {
            radius: 10.0,
            sides: 5,
            xf: Affine::IDENTITY,
            radii: vec![],
            kinds: vec![],
            radii_relative: false,
            spoke_ratio,
            star_ratio: None,
            rounded: 0.0,
            randomized: 0.0,
            pie: (0.0, 360.0),
            arc_mode: EllipseMode::Whole,
        };
        let mut v = serde_json::to_value(&shape).unwrap_or_default();
        v["sides"] = json!(sides);
        serde_json::from_value(v).unwrap_or_else(|e| panic!("{e}"))
    }

    /// A stored arc of an ellipse keeps its anchor count, writes none at 4 and reads 4 without one;
    /// a count out of range is brought into 2 to 1000.
    #[test]
    fn a_stored_ellipse_arc_keeps_its_anchor_count() {
        let arc = |anchors| CustomShape::Ellipse { w: 20.0, h: 10.0, pie: (0.0, 90.0), arc_mode: EllipseMode::Arc, xf: Affine::IDENTITY, anchors };
        let read = |v: Value| serde_json::from_value::<CustomShape>(v).unwrap();
        let six = serde_json::to_value(arc(6)).unwrap();
        assert_eq!(read(six.clone()), arc(6));
        assert_eq!(arc(6).to_path().anchor_count(), 6);
        let four = serde_json::to_value(arc(4)).unwrap();
        assert!(four.get("anchors").is_none(), "{four}");
        assert_eq!(read(four), arc(4));
        for (count, want) in [(0u32, 2), (u32::MAX, 1000)] {
            let mut v = six.clone();
            v["anchors"] = json!(count);
            assert_eq!(read(v), arc(want), "{count}");
        }
    }

    #[test]
    fn a_file_point_count_is_clamped_as_the_tools_clamp_it() {
        let star = read_back(Some(0.5), u64::from(u32::MAX));
        let CustomShape::Polygon { sides, .. } = &star else { panic!("a polygon") };
        assert_eq!(*sides, 1000);
        let CustomShape::Polygon { sides, .. } = read_back(None, 0) else { panic!("a polygon") };
        assert_eq!(sides, 2);
        let Some(LiveShape::Star { points, .. }) = star.to_live_shape() else { panic!("a live star") };
        assert_eq!(points, 1000);
        assert_eq!(star.to_path().anchor_count(), 2000);
        let polygon = read_back(None, u64::from(u32::MAX));
        let Some(LiveShape::Polygon { sides, .. }) = polygon.to_live_shape() else { panic!("a live polygon") };
        assert_eq!(sides, 1000);
        let Some(LiveShape::Polygon { sides, .. }) = read_back(None, 0).to_live_shape() else { panic!("a live polygon") };
        assert_eq!(sides, 3);
        let Some(LiveShape::Star { points, .. }) = read_back(Some(0.5), 0).to_live_shape() else { panic!("a live star") };
        assert_eq!(points, 2);
    }

    /// A polygon's ratio from when it was a star is stored with it, since its live shape has no
    /// place for it, and read back with that live shape.
    #[test]
    fn a_polygon_keeps_the_ratio_it_had_as_a_star() {
        let mut shape = read_back(None, 5);
        assert!(!shape.needs_extra_storage(), "a plain polygon needs only its live shape");
        let CustomShape::Polygon { star_ratio, .. } = &mut shape else { panic!("a polygon") };
        *star_ratio = Some(0.382);
        assert!(shape.needs_extra_storage());
        let text = serde_json::to_string(&shape).unwrap_or_default();
        let live = shape.to_live_shape().unwrap_or_else(|| panic!("a live polygon"));
        let back = CustomShape::from_live_shape(&live, serde_json::from_str(&text).ok());
        assert!(matches!(back, Some(CustomShape::Polygon { spoke_ratio: None, star_ratio: Some(r), .. }) if r == 0.382), "{back:?}");

        // Stored settings with both ratios are a star's, so the kept one is dropped.
        let mut both = shape.clone();
        let CustomShape::Polygon { spoke_ratio, .. } = &mut both else { panic!("a polygon") };
        *spoke_ratio = Some(0.4);
        let back = CustomShape::from_live_shape(&live, Some(both));
        assert!(matches!(back, Some(CustomShape::Polygon { spoke_ratio: Some(r), star_ratio: None, .. }) if r == 0.4), "{back:?}");

        // A star keeps only its own ratio.
        let star = read_back(Some(0.4), 5);
        let live = star.to_live_shape().unwrap_or_else(|| panic!("a live star"));
        let back = CustomShape::from_live_shape(&live, Some(shape));
        assert!(matches!(back, Some(CustomShape::Polygon { spoke_ratio: Some(_), star_ratio: None, .. })), "{back:?}");
    }

    /// A whole star draws every point whatever its pie angles hold, so it stays live.
    #[test]
    fn a_whole_star_with_other_pie_angles_is_live() {
        let mut star = read_back(Some(0.5), 5);
        let CustomShape::Polygon { pie, .. } = &mut star else { panic!("a polygon") };
        *pie = (0.0, 90.0);
        assert!(matches!(star.to_live_shape(), Some(LiveShape::Star { points: 5, .. })), "{star:?}");
    }

    /// A 1000-point star with a radius on each of its 2000 corners, written and read back.
    fn round_trip(arc_mode: EllipseMode) -> CustomShape {
        let mut star = read_back(Some(0.5), 1000);
        let CustomShape::Polygon { radii, kinds, pie, arc_mode: mode, .. } = &mut star else { panic!("a polygon") };
        *radii = vec![12.0; 2000];
        *kinds = vec![CornerKind::Round; 2000];
        *pie = (0.0, 90.0);
        *mode = arc_mode;
        let mut node = Node::path(vectorcraft_doc::NodeId(1), PathData::default(), vectorcraft_doc::Appearance::default_art());
        star.write_to_node(&mut node);
        CustomShape::read(&node).unwrap_or_else(|| panic!("a shape"))
    }

    /// A live star's stored entry holds a long corner list, and its pie angles still read back.
    #[test]
    fn a_live_star_with_many_corners_keeps_its_pie_angles() {
        let back = round_trip(EllipseMode::Whole);
        let CustomShape::Polygon { pie, radii, kinds, .. } = &back else { panic!("a polygon") };
        assert_eq!(*pie, (0.0, 90.0));
        assert_eq!(radii.len(), 2000);
        assert_eq!(kinds.len(), 2000);
    }

    /// A sliced star has no `LiveShape`, so its stored entry holds every corner and still reads back.
    #[test]
    fn a_sliced_star_with_many_corners_reads_back() {
        let back = round_trip(EllipseMode::Slice);
        let CustomShape::Polygon { pie, radii, arc_mode, .. } = &back else { panic!("a polygon") };
        assert_eq!(*pie, (0.0, 90.0));
        assert_eq!(*arc_mode, EllipseMode::Slice);
        assert_eq!(radii.len(), 2000);
    }

    /// Any affine map of an outline is found again, also of a long, thin one, and only a move of
    /// points on a line or in one place.
    #[test]
    fn the_map_between_two_outlines_is_found_again() {
        let pts = |p: &[(f64, f64)]| p.iter().map(|p| Point::from(*p)).collect::<Vec<_>>();
        let any = Affine::new([1.5, 0.4, -0.8, 2.0, 30.0, -12.0]);
        let mirror = Affine::translate((5.0, 9.0)) * Affine::rotate(0.6) * Affine::scale_non_uniform(2.0, -2.0);
        let shift = Affine::translate((7.0, 8.0));
        let plane = pts(&[(0.0, 0.0), (100.0, 10.0), (40.0, 70.0), (-20.0, 35.0)]);
        let triangle = pts(&[(0.0, 0.0), (100.0, 0.0), (40.0, 70.0), (40.0, 70.0)]);
        let line = pts(&[(0.0, 0.0), (10.0, 20.0), (30.0, 60.0)]);
        let spot = pts(&[(3.0, 4.0), (3.0, 4.0)]);
        let map = |from: &[Point], m: Affine| {
            let to: Vec<Point> = from.iter().map(|p| m * *p).collect();
            let found = fit_affine(from, &to);
            found.filter(|f| from.iter().zip(&to).all(|(p, t)| (*f * *p).distance(*t) < 1e-9)).is_some()
        };
        let thin: Vec<Point> = plane.iter().map(|p| Point::new(p.x * 1e3, p.y * 1e-4)).collect();
        assert_eq!([any, mirror, shift].map(|m| map(&plane, m)), [true, true, true]);
        assert!(fit_affine(&thin, &thin.iter().map(|p| mirror * *p).collect::<Vec<_>>()).is_some_and(|m| m.as_coeffs()[1].abs() > 1.0));
        assert_eq!([any, mirror, shift].map(|m| map(&triangle, m)), [true, true, true]);
        assert_eq!([any, mirror, shift].map(|m| map(&line, m)), [false, false, true]);
        assert!(map(&spot, shift));
        assert_eq!(fit_affine(&plane, &[Point::new(f64::NAN, 0.0); 4]), None);
        assert_eq!(fit_affine(&[], &[]), None);
    }

    /// A spiral written before it could be turned reads back as drawn.
    #[test]
    fn a_spiral_stored_without_a_map_reads_back() {
        let v: CustomShape = serde_json::from_value(json!({
            "shape": "spiral", "center": serde_json::to_value(Point::new(10.0, 20.0)).unwrap_or_default(),
            "radius": 30.0, "turns": 3.0, "divergence": 1.0, "inner_radius": 0.0, "clockwise": true,
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(v, CustomShape::Spiral { xf, .. } if xf == Affine::IDENTITY), "{v:?}");
        assert!(!serde_json::to_string(&v).unwrap_or_default().contains("xf"), "the identity is not written");
    }

    /// The longest corner values a 1000-point star can hold still fit in the stored entry.
    #[test]
    fn the_longest_star_entry_fits_the_read_limit() {
        let mut star = read_back(Some(0.5), 1000);
        let CustomShape::Polygon { radius, radii, kinds, .. } = &mut star else { panic!("a polygon") };
        *radius = -f64::MAX;
        *radii = vec![-1.2345678901234567e-300; 2000];
        *kinds = vec![CornerKind::InvertedRound; 2000];
        let len = serde_json::to_string(&Stored { shape: star, snapped: true }).map(|s| s.len()).unwrap_or(usize::MAX);
        assert!(len <= MAX_STORED, "{len}");
    }
}
