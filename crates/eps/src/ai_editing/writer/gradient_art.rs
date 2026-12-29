//! Gradients the data has no paint for, written as art the `.ai` reader reads live: a freeform
//! gradient as a gradient mesh ([`super::meshes`]) clipped to the shape it paints, and a gradient
//! along or across a stroke as pieces of the stroke, each filled with a linear gradient, clipped to
//! the stroke's outline ([`gradient_slices`], the pieces the PDF and SVG writers paint too). The
//! pieces of one stroke share one gradient definition: each places the whole gradient so that its
//! own part of it falls on the piece. A piece that reaches well past its part's ends, on the
//! outside of a bend, has that part as a gradient of its own.

#[cfg(test)]
use std::cell::Cell;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point, Rect, Shape};
use vectorcraft_color::cms::Model;
use vectorcraft_color::freeform::{painted_box, spread_scale};
use vectorcraft_color::gradient::GradientGeom;
use vectorcraft_color::{Color, Freeform, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::stroke_geometry::{Slice, gradient_slices};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, FillLayer, Node, NodeId, NodeKind, StrokeLayer};

use super::copies::anchor_count;
use super::meshes::patch_objects;
use super::paints::{MIXES_PAST_LIMIT, SPREAD, STOP_MIXES, curve_as_stops, writable_gradient};
use super::{MAX_NEST, Writer, Xy};
use crate::ai_editing::AiVersion;
use crate::ai_ops::without_mixed_inks;
use crate::gradient_midpoints::written_runs;

pub(in crate::ai_editing) const GRADIENT_ART: &str = "freeform gradients are written as gradient meshes, and gradients along or across strokes as pieces of the stroke filled with linear gradients, in the editing data for other apps";
const MIXES_PAST_PIECE_BUDGET: &str = "stroke gradients omit the stops that show spot inks printed over each other when the stroke pieces can't hold all of them, and those pieces are not linked to a gradient swatch, in the editing data for other apps";

/// The most even patches along the longer side of the box a freeform gradient's mesh covers, and the
/// least size of one, in document units.
const FREEFORM_PATCHES: f64 = 16.0;
const LEAST_PATCH: f64 = 2.0;
/// How far past the box a freeform gradient is placed on the shape it paints reaches, in document
/// units, before the mesh gets a line where the colors start to run on ([`mesh_lines`]): more than
/// the outline of a stroke is off by.
const EDGE_PAST: f64 = 0.05;
/// The most patches of all the freeform gradients in a file. Past it they are their average color.
const MAX_FREEFORM_PATCHES: usize = 262_144;
/// Flattening tolerance of the path a stroke's pieces follow, how far they reach past the stroke's
/// edge, and how far opaque ones reach into their neighbors, in document units.
const PIECE_TOL: f64 = 0.05;
const PIECE_MARGIN: f64 = 0.5;
const PIECE_GROW: f64 = 0.25;
/// How far past its part of the gradient a piece may show the whole one run on, as a fraction of
/// the gradient's length ([`reaches_past`]).
const PIECE_PAST: f64 = 0.005;
/// The most pieces a stroke is written as, and the most in art cut to a clipping object, where each
/// is cut by a path operation. Past it the stroke is its outline in the gradient's average color.
const MAX_PIECES: usize = 4096;
const MAX_CUT_PIECES: usize = 256;
/// The most gradient stops a stroke's pieces show between them ([`piece_nodes`]), and the most all
/// the strokes' pieces in a file do.
const MAX_PIECE_STOPS: usize = 65_536;
pub(super) const MAX_FILE_STOPS: usize = 1_048_576;

#[cfg(test)]
thread_local! {
    /// The most patches of all the freeform gradients in a file on this thread.
    pub(in crate::ai_editing) static FREEFORM_LIMIT: Cell<usize> = const { Cell::new(MAX_FREEFORM_PATCHES) };
}

/// The most patches of all the freeform gradients in a file.
#[cfg(not(test))]
pub(super) const fn max_freeform_patches() -> usize {
    MAX_FREEFORM_PATCHES
}

#[cfg(test)]
pub(super) fn max_freeform_patches() -> usize {
    FREEFORM_LIMIT.with(Cell::get)
}

impl Writer<'_> {
    /// `p` with its freeform gradient's points placed on box `bounds`, when art here can be written
    /// as gradient meshes (otherwise `None`: [`Writer::placed`] gives its average color). A mesh
    /// holds no overprint, so paint that overprints isn't written as one. Its `geom` runs from
    /// corner to corner of `bounds`, which the points' spreads are fractions of.
    pub(super) fn freeform_kept(&self, p: &Paint, overprint: bool, bounds: Rect) -> Option<Paint> {
        let Paint::Gradient(g) = p else { return None };
        if g.gradient.kind != GradientKind::Freeform || overprint || self.flat_gradients || !self.meshes_here() {
            return None;
        }
        let b = painted_box(bounds)?;
        let freeform = g.freeform_on(b).into_owned();
        if !self.version.holds(15) && see_through(&freeform) {
            return None;
        }
        let geom = GradientGeom { start: b.origin(), end: Point::new(b.x1, b.y1), aspect: 1.0, focal: None };
        Some(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), freeform: Some(freeform), ..(**g).clone() })))
    }

    /// `path` painted with freeform gradient `g` ([`Self::freeform_kept`]) as a clipping group of a
    /// gradient mesh, of transparency `xy`. False, writing nothing, when the mesh would not read
    /// back as it is or there is no room for it ([`Self::fitted_art`]).
    pub(super) fn freeform_art(&mut self, path: &PathData, rule: FillRule, g: &GradientPaint, xy: Xy) -> bool {
        let Some(mesh) = self.freeform_mesh(path.to_bezpath().bounding_box(), g).filter(|_| self.nest < MAX_NEST) else { return false };
        match self.mesh_fits(&mesh) {
            Some(true) => {}
            Some(false) => {
                self.flat_at_limit();
                return false;
            }
            None => return false,
        }
        let Some(left) = self.freeform_patches.checked_sub(patch_objects(&mesh)) else {
            self.gradients_flat += 1;
            return false;
        };
        let Some(art) = self.fitted_art(path, rule, vec![Node::new(NodeId(0), NodeKind::Mesh(mesh))]) else { return false };
        self.freeform_patches = left;
        (self.wrote_gradient_art, self.wrote_freeform) = (true, true);
        self.warn(GRADIENT_ART);
        // This mesh scales with a symbol's art as the path it fills does.
        let fixed = self.wrote_fixed;
        self.clipped_art(&art, xy);
        self.wrote_fixed = fixed;
        true
    }

    /// A mesh over box `area` whose points take the colors freeform gradient `g` has there: mixed
    /// in the model its points share, in inks when they differ in a CMYK document, as the canvas
    /// draws it. Lab colors, which the data's meshes don't hold, are converted to the document's, and so
    /// are RGB colors in a CMYK document. On a side where `area` reaches more than [`EDGE_PAST`] past
    /// the box `g` is placed on, the mesh has a line where the colors start to run on, so none from
    /// farther in show past it.
    fn freeform_mesh(&self, area: Rect, g: &GradientPaint) -> Option<GradientMesh> {
        let on = g.geom.map_or(area, |at| Rect::from_points(at.start, at.end));
        let shape = painted_box(area)?;
        let longer = shape.width().max(shape.height());
        // A little past the shape, so its edge doesn't lie on the mesh's.
        let area = shape.inflate(longer * 0.01, longer * 0.01);
        let across = (longer / LEAST_PATCH).ceil().clamp(2.0, FREEFORM_PATCHES);
        let steps = |len: f64| (across * len / area.width().max(area.height())).ceil().clamp(2.0, across) as u32;
        let (cms, model, intent) = (&self.cms, self.doc.color_mode.model(), self.cms.settings().intent);
        let mut freeform = g.freeform_on(on);
        if freeform.shared_model().is_none() && self.doc.color_mode == ColorMode::Cmyk {
            for p in &mut freeform.to_mut().points {
                p.color = cms.convert(&p.color, model, intent);
            }
        }
        // Past the box the gradient is placed on, the colors at its edge run on, as on the canvas,
        // which draws an opacity mask's art in screen colors. A symbol's or pattern's definition,
        // which masks and other art share, has the colors of the other art.
        let in_inks = self.doc.color_mode == ColorMode::Cmyk && self.mask_level.is_none();
        let field = freeform.model_field(spread_scale(on)).padded(on, freeform.page_grid(on, 1.0, in_inks));
        // Just past the edge, where the colors are those that run on.
        let edge = field.edge_box().unwrap_or(on).inflate(on.width() * 1e-6, on.height() * 1e-6);
        let us = mesh_lines(
            steps(area.width()),
            [(shape.x0 < on.x0 - EDGE_PAST, edge.x0), (shape.x1 > on.x1 + EDGE_PAST, edge.x1)]
                .map(|(past, x)| past.then(|| (x - area.x0) / area.width())),
        );
        let vs = mesh_lines(
            steps(area.height()),
            [(shape.y0 < on.y0 - EDGE_PAST, edge.y0), (shape.y1 > on.y1 + EDGE_PAST, edge.y1)]
                .map(|(past, y)| past.then(|| (y - area.y0) / area.height())),
        );
        let place = |u: f64, v: f64| Point::new(area.x0 + u * area.width(), area.y0 + v * area.height());
        // Past the edge the canvas of an RGB document mixes the outer cells' display colors, not their
        // Lab colors. RGB, CMYK and gray points keep the mix of their own numbers there.
        let lab_shown = self.doc.color_mode == ColorMode::Rgb && field.model() == Some(Model::Lab);
        Some(GradientMesh::from_grid(&us, &vs, &place, &|_, _, p| {
            if lab_shown {
                let (shown, opacity) = field.display_sample(p);
                let [r, g, b] = cms.srgb_to_rgb(shown);
                return (Color::rgb(r, g, b), opacity);
            }
            let (color, opacity) = field.sample(p);
            let other = match color {
                Color::Lab { .. } => true,
                Color::Rgb { .. } => self.doc.color_mode == ColorMode::Cmyk,
                _ => false,
            };
            (if other { cms.convert(&color, model, intent) } else { color }, opacity)
        }))
    }

    /// Stroke `s` of `path`, whose gradient runs along or across it, as a clipping group of its
    /// pieces cut to its `outline`, of transparency `xy`. False, writing nothing, when `s` has no
    /// such gradient or it can't be written so.
    pub(super) fn stroke_gradient_art(&mut self, path: &PathData, rule: FillRule, s: &StrokeLayer, outline: &PathData, xy: Xy) -> bool {
        if self.flat_gradients || self.nest >= MAX_NEST {
            return false;
        }
        let Some(g) = s.path_gradient().filter(|g| !g.gradient.stops.is_empty()) else { return false };
        // The whole ramp, as a linear gradient that pads.
        let linear = Gradient { kind: GradientKind::Linear, ..g.gradient.clone() };
        let spread = linear.is_spread();
        // The canvas draws the slices in screen colors.
        let stops = curve_as_stops(&linear, self.doc, true);
        let ramp = written_runs(&stops, self.doc, true);
        if !writable_gradient(&ramp) {
            return false;
        }
        let grow = if ramp.stops.iter().all(|s| s.opacity >= 1.0) { PIECE_GROW } else { 0.0 };
        let pieces = gradient_slices(&path.to_bezpath(), rule, s, PIECE_TOL, PIECE_MARGIN, grow);
        let most = if self.clip.is_some() { MAX_CUT_PIECES } else { MAX_PIECES };
        if pieces.is_empty() || pieces.len() > most {
            return false;
        }
        // Stops that mix a spot ink with process inks are in process colors before the ramp is cut.
        let ramp: &Gradient = &ramp;
        let stops_left = MAX_PIECE_STOPS.min(self.piece_stops);
        let nodes = |ramp: &Gradient, most: usize| {
            // A stroke whose gradient is a swatch's keeps its pieces linked to it.
            let whole = GradientPaint { swatch: g.swatch.clone(), ..GradientPaint::new(ramp.clone()) };
            piece_nodes(&pieces, &whole, grow, s.overprint, most)
        };
        let mut process = without_mixed_inks(self.doc, ramp, crate::import::MAX_GRADIENT_STOPS);
        let mut art = nodes(process.as_ref().map_or(ramp, |(process, _)| process), stops_left);
        // Pieces that can't hold the stops added between two spot inks are written without them.
        let past_piece_budget = art.is_none() && process.is_some();
        if past_piece_budget {
            process = without_mixed_inks(self.doc, ramp, 0);
            art = nodes(process.as_ref().map_or(ramp, |(process, _)| process), stops_left);
        }
        let Some((art, shown)) = art else {
            // Only the stops left for the file are too few when the pieces fit what one stroke may
            // have. The count is of use in an art style's object alone.
            let in_style = self.in_look || self.hidden > 0;
            let fits_alone = || nodes(process.as_ref().map_or(ramp, |(process, _)| process), MAX_PIECE_STOPS).is_some();
            if in_style && stops_left < MAX_PIECE_STOPS && fits_alone() {
                self.gradients_flat += 1;
            }
            return false;
        };
        let Some(art) = self.fitted_art(outline, FillRule::NonZero, art) else { return false };
        self.piece_stops -= shown;
        self.wrote_gradient_art = true;
        // Reported as the gradient of a fill is: its curve is written as stops, its runs repeated.
        if !linear.method.is_classic() {
            self.warn_curve(&linear);
        }
        if spread {
            self.warn(SPREAD);
        }
        if let Some((_, left_out)) = process {
            self.warn(STOP_MIXES);
            if past_piece_budget {
                self.warn(MIXES_PAST_PIECE_BUDGET);
            } else if left_out {
                self.warn(MIXES_PAST_LIMIT);
            }
        }
        self.warn(GRADIENT_ART);
        self.clipped_art(&art, xy);
        true
    }

    /// The members of the group that [`Self::clipped_art`] writes `art` in: the clipping path
    /// `path` (filled by `rule`) and `art`, or in art cut to a clipping object what that object and
    /// `path` cut out of the paths of `art`. `None`, with a warning, when the group and its members
    /// don't all fit within the limits on objects and, in a copy of art, on the anchors of copies
    /// ([`Self::take_art`]): some of the pieces alone would leave part of the shape unpainted, where
    /// its average color may still fit.
    fn fitted_art(&mut self, path: &PathData, rule: FillRule, art: Vec<Node>) -> Option<Vec<Arc<Node>>> {
        let members: Vec<Arc<Node>> = if self.clip.is_some() {
            let region = self.cut(path, rule);
            let outer = self.clip.replace(region);
            let mut cut = Vec::with_capacity(art.len());
            for mut n in art {
                if let NodeKind::Path { path, rule, .. } = &mut n.kind {
                    (*path, *rule) = (self.cut(path, *rule), FillRule::NonZero);
                }
                cut.push(Arc::new(n));
            }
            self.clip = outer;
            cut
        } else {
            let mut clip = Node::path(NodeId(0), path.clone(), Appearance::default());
            if let NodeKind::Path { rule: r, .. } = &mut clip.kind {
                *r = rule;
            }
            std::iter::once(clip).chain(art).map(Arc::new).collect()
        };
        // The group is an object too, and a mesh counts as its patches.
        let count = members.iter().fold(1_usize, |n, m| {
            n.saturating_add(match &m.kind {
                NodeKind::Mesh(mesh) => patch_objects(mesh),
                _ => m.path_data().map_or(1, |p| super::object_count(p.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count())),
            })
        });
        let anchors = members.iter().fold(0_usize, |n, m| {
            let own = m.path_data().map_or(0, |p| anchor_count(&p.subpaths));
            // A piece that nothing is left of isn't written.
            let look = if own == 0 { 0 } else { self.look_text(m.appearance.fill(), m.appearance.stroke()) };
            n.saturating_add(own).saturating_add(look)
        });
        if !self.has_art_room(count, anchors) {
            self.flat_at_limit();
            return None;
        }
        Some(members)
    }

    /// Count a gradient written as its average color because its art passes the object limit, with the
    /// limit's warning. In the drawn look of a group written with an art style, the group is written
    /// without the style ([`Writer::member_lost`]): written once, it takes fewer objects, which may
    /// leave room for the gradient's art.
    fn flat_at_limit(&mut self) {
        self.warn(super::OBJECT_LIMIT);
        self.gradients_flat += 1;
        self.gradients_limited += 1;
        self.member_lost |= self.in_look && self.group_level.is_some();
    }

    /// `members` ([`Self::fitted_art`]) as a clipping group of transparency `xy`
    /// ([`Self::clip_group`]), or in art cut to a clipping object, which cut them already, as a
    /// group, in the lock and hidden state set before it.
    fn clipped_art(&mut self, members: &[Arc<Node>], xy: Xy) {
        let state = self.state;
        self.nest += 1;
        self.drawn += 1;
        if self.clip.is_none() {
            self.clip_group(members, xy);
        } else if self.open_group("u") {
            // Nothing follows the group's state block, so the object's dictionary goes with it.
            let clip = self.clip.take();
            for m in members {
                self.node(m);
            }
            self.clip = clip;
            if let Some((locked, hidden)) = state {
                self.state(locked, hidden);
            }
            self.end_group("U", xy);
        }
        self.drawn -= 1;
        self.nest -= 1;
    }
}

/// Is `n` painted with a freeform gradient or a gradient along or across its stroke, which this
/// module may write as a group of its own? A freeform gradient that overprints, and in the data of a
/// `version` before 15 one with a see-through point, is always its average color
/// ([`Writer::freeform_kept`]). One without points of its own gets them on the box it paints, so it
/// may be art there whatever its stops' opacities.
pub(super) fn holds_gradient_art(n: &Node, version: AiVersion) -> bool {
    super::visible_items(n).iter().any(|i| {
        let freeform = matches!(i.paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform
            && !i.overprint()
            && !(!version.holds(15) && g.freeform.as_ref().is_some_and(see_through)));
        freeform || matches!(i, AppearanceItem::Stroke(s) if s.path_gradient().is_some())
    })
}

/// Where the lines of a mesh cross it, from 0 to 1: `n` even steps, and a line at each of `edges`
/// inside the mesh. An even line less than a hundredth of a step from one of those is left out, as
/// a patch between them could be too narrow to read back.
fn mesh_lines(n: u32, edges: [Option<f64>; 2]) -> Vec<f64> {
    let edges: Vec<f64> = edges.into_iter().flatten().filter(|at| *at > 0.0 && *at < 1.0).collect();
    let near = 0.01 / f64::from(n);
    let even = (0..=n).filter(|&i| i == 0 || i == n || edges.iter().all(|at| (f64::from(i) / f64::from(n) - at).abs() >= near));
    let mut lines: Vec<f64> = even.map(|i| f64::from(i) / f64::from(n)).collect();
    lines.extend(edges);
    lines.sort_by(f64::total_cmp);
    lines
}

/// Has freeform gradient `f` a point that isn't opaque, which version 14's meshes can't hold?
fn see_through(f: &Freeform) -> bool {
    f.points.iter().any(|p| p.opacity < 1.0)
}

/// The paths `pieces` of a stroke are written as ([`piece_node`]) and how many gradient stops they
/// show between them, a piece of one color counted as one stop. `None` past `most` stops, or when a
/// piece can't be written.
fn piece_nodes(pieces: &[Slice], whole: &GradientPaint, grow: f64, overprint: bool, most: usize) -> Option<(Vec<Node>, usize)> {
    let (mut art, mut shown) = (Vec::with_capacity(pieces.len()), 0_usize);
    for piece in pieces {
        let n = piece_node(piece, whole, grow, overprint)?;
        shown += match n.appearance.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => g.gradient.stops.len(),
            _ => 1,
        };
        if shown > most {
            return None;
        }
        art.push(n);
    }
    Some((art, shown))
}

/// Piece `piece` of a stroke painted with `whole`, its whole gradient: a path filled with it, placed
/// so that the piece's part of the ramp runs from one end of the piece to the other, or with that
/// part alone where the piece reaches past its ends ([`reaches_past`]). A piece of one color (the
/// outside of a sharp corner, a cap) is filled with that color, its opacity the path's. `None` when
/// the piece needs its part alone and the data can't hold it: with stops at its ends and midpoints
/// it can have more than the whole gradient, and more than the reader reads ([`writable_gradient`]).
fn piece_node(piece: &Slice, whole: &GradientPaint, grow: f64, overprint: bool) -> Option<Node> {
    let (from, to) = piece.span;
    let run = (piece.to - piece.from) / (to - from);
    let (paint, opacity) = if (to - from).abs() > 1e-9 && run.is_finite() && run.hypot() > 1e-9 {
        let start = piece.from - run * from;
        let (g, start, end) = if reaches_past(piece, 1.5 * grow + PIECE_PAST * run.hypot()) {
            let part = Some(linked_span(&whole.gradient, from as f32, to as f32)).filter(writable_gradient)?;
            (GradientPaint::new(part), piece.from, piece.to)
        } else {
            (whole.clone(), start, start + run)
        };
        let geom = GradientGeom { start, end, aspect: 1.0, focal: None };
        (Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), angle: geom.angle_deg(), ..g })), 1.0)
    } else {
        one_color(&whole.gradient, from as f32)
    };
    let items = vec![AppearanceItem::Fill(FillLayer { overprint, ..FillLayer::new(paint) })];
    let mut n = Node::path(NodeId(0), PathData::from_bezpath(&piece.shape), Appearance { items, ..Default::default() });
    n.opacity = opacity;
    Some(n)
}

/// Does `piece` reach more than `by` past an end where the ramp goes on, as on the outside of a
/// bend? Its part of the gradient stays one color there, where the whole gradient would run on.
fn reaches_past(piece: &Slice, by: f64) -> bool {
    let axis = piece.to - piece.from;
    let length = axis.hypot();
    let goes_on = |t: f64| t > 1e-6 && t < 1.0 - 1e-6;
    let (start, end) = (goes_on(piece.span.0), goes_on(piece.span.1));
    piece.shape.elements().iter().filter_map(|e| e.end_point()).any(|p| {
        let along = (p - piece.from).dot(axis) / length;
        (start && along < -by) || (end && along > length + by)
    })
}

/// The part of `g` from `from` to `to`, its ends and midpoints linked as [`one_color`] links a color.
/// Where `g` has an unlinked stop, as at a step from a linked color to one that isn't, the part's
/// stays unlinked.
fn linked_span(g: &Gradient, from: f32, to: f32) -> Gradient {
    let mut part = g.span_in_inks(from, to);
    let unlinked = |t: f32| g.stops.iter().any(|s| s.swatch.is_none() && (s.offset - t).abs() < 1e-5);
    for s in part.stops.iter_mut().filter(|s| s.swatch.is_none()) {
        let at = from + (to - from) * s.offset;
        if unlinked(at) {
            continue;
        }
        if let (Paint::Solid { color, swatch: Some(name), tint }, _) = one_color(g, at) {
            (s.color, s.swatch, s.tint) = (color, Some(name), tint);
        }
    }
    part
}

/// The color `g` has at `t` and its opacity, linked to a global swatch where a stop is, or where
/// all the stops are tints of one swatch.
fn one_color(g: &Gradient, t: f32) -> (Paint, f32) {
    let (color, opacity) = g.sample_keep_model(t);
    let at = g.span_in_inks(t, t).stops.into_iter().next().filter(|s| s.swatch.is_some() && s.plates.is_none());
    if let Some(s) = at {
        return (Paint::Solid { color: s.color, swatch: s.swatch, tint: s.tint }, opacity);
    }
    let link = g.stops.first().and_then(|s| s.swatch.as_ref());
    if link.is_none() || g.stops.iter().any(|s| s.swatch.as_ref() != link || s.plates.is_some()) {
        return (Paint::solid(color), opacity);
    }
    let mut tints = g.clone();
    for s in &mut tints.stops {
        s.color = Color::Gray { k: s.tint };
    }
    let tint = if let (Color::Gray { k }, _) = tints.sample_keep_model(t) { k } else { 1.0 };
    (Paint::Solid { color, swatch: link.cloned(), tint }, opacity)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, shapes};
    use vectorcraft_color::{FreeformPoint, GradientStop};
    use vectorcraft_doc::{Document, OpacityMask, StrokeGradientMode, Symbol};

    use super::*;

    const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
    const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

    /// A two-stop gradient whose midpoint is at 80%.
    fn late_midpoint() -> GradientPaint {
        GradientPaint::new(Gradient::new(
            GradientKind::Linear,
            vec![GradientStop { midpoint: 0.8, ..GradientStop::new(0.0, RED) }, GradientStop::new(1.0, BLUE)],
        ))
    }

    /// A stroke `width` wide with [`late_midpoint`] along it.
    fn along(width: f64) -> StrokeLayer {
        let mut st = StrokeLayer::new(Paint::Gradient(Box::new(late_midpoint())), width);
        st.gradient_mode = StrokeGradientMode::Along;
        st
    }

    /// Art that a clipping path cannot cut is left out, and a warning says so.
    #[test]
    fn art_too_complex_to_cut_is_left_out_with_a_warning() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let across = shapes::rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
            across.subpaths.into_iter().chain(shapes::rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
        };
        let bars = PathData::new((0..1100).flat_map(bar).collect());
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let doc = Document::new(600.0, 600.0);
        for clip in [None, Some(square.clone())] {
            let mut w = Writer { clip, ..Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0)) };
            assert!(!w.cut(&square, FillRule::NonZero).is_empty());
            assert_eq!(w.warnings, [""; 0]);
            assert!(w.cut(&bars, FillRule::NonZero).is_empty());
            assert_eq!(w.warnings, [super::super::NOT_CUT]);
        }
    }

    /// Beside a bend a piece has its own part of the gradient, with the midpoint as a stop of its
    /// own: its stops count, not the whole gradient's.
    #[test]
    fn the_stops_a_strokes_pieces_show_are_those_written() {
        let mut path = kurbo::BezPath::new();
        path.move_to((10.0, 50.0));
        path.line_to((60.0, 50.0));
        path.line_to((85.0, 50.0 + 1875_f64.sqrt()));
        let pieces = gradient_slices(&path, FillRule::NonZero, &along(20.0), PIECE_TOL, PIECE_MARGIN, PIECE_GROW);
        let nodes = |most| piece_nodes(&pieces, &late_midpoint(), PIECE_GROW, false, most);
        let Some((art, shown)) = nodes(usize::MAX) else { panic!("the pieces are written") };
        let mut stops: Vec<usize> =
            art.iter().filter_map(|n| if let Paint::Gradient(g) = n.appearance.fill_paint() { Some(g.gradient.stops.len()) } else { None }).collect();
        let of_one_color = art.len() - stops.len();
        stops.sort_unstable();
        assert_eq!(stops, [2, 3], "the half before the bend and the half with the midpoint");
        assert_eq!(shown, 5 + of_one_color);
        assert!(nodes(shown).is_some() && nodes(shown - 1).is_none());
    }

    /// At a step from a color linked to a swatch to one that isn't, a part of the gradient keeps
    /// both colors.
    #[test]
    fn a_part_with_a_step_out_of_a_linked_color_keeps_the_step() {
        let red = |t| GradientStop { swatch: Some("Red Ink".into()), ..GradientStop::new(t, RED) };
        let g = Gradient::new(GradientKind::Linear, vec![red(0.0), red(0.3), GradientStop::new(0.3, BLUE), GradientStop::new(1.0, BLUE)]);
        let part = linked_span(&g, 0.0, 0.6);
        let stops: Vec<(Color, Option<&str>)> = part.stops.iter().map(|s| (s.color, s.swatch.as_deref())).collect();
        assert_eq!(stops, [(RED, Some("Red Ink")), (RED, Some("Red Ink")), (BLUE, None), (BLUE, None)]);
    }

    /// A mesh's edges are lines among its even ones, which stay beside them unless an edge is all but
    /// on one; an edge that isn't inside the mesh adds none.
    #[test]
    fn a_mesh_has_lines_at_its_edges_among_the_even_ones() {
        assert_eq!(mesh_lines(4, [None, None]), [0.0, 0.25, 0.5, 0.75, 1.0]);
        assert_eq!(mesh_lines(4, [Some(0.1), Some(0.76)]), [0.0, 0.1, 0.25, 0.5, 0.75, 0.76, 1.0]);
        assert_eq!(mesh_lines(4, [Some(0.001), Some(0.7501)]), [0.0, 0.001, 0.25, 0.5, 0.7501, 1.0]);
        assert_eq!(mesh_lines(2, [Some(-0.1), Some(1.0)]), [0.0, 0.5, 1.0]);
    }

    /// In a copy of art, a stroke whose pieces have more anchors than there is room for is its outline
    /// in its average color, and no art is left out. With room for just those anchors it is its pieces.
    #[test]
    fn a_stroke_without_room_for_the_anchors_of_its_pieces_is_its_average_color() {
        // GUARDS: the pieces that fit were written, and the copy was left out for the others.
        let doc = Document::new(200.0, 100.0);
        let path = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 60.0));
        let stroked = Node::path(NodeId(0), path, Appearance { items: vec![AppearanceItem::Stroke(along(4.0))], ..Default::default() });
        // The anchors written with room for `room`, whether the stroke is its pieces and whether it is
        // its average color.
        let copy = |room: usize| {
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            (w.copied, w.max_copied_anchors) = (1, room);
            w.node(&stroked);
            assert_eq!((w.left_out, w.missing_anchors), (0, 0), "room for {room}");
            let warned = |text: &str| w.warnings.iter().any(|x| x == text);
            (w.copied_anchors, warned(GRADIENT_ART), warned(super::super::GRADIENTS))
        };
        let (all, ..) = copy(super::super::MAX_COPIED_ANCHORS);
        assert_eq!(copy(all), (all, true, false));
        let (outline, pieces, average) = copy(all - 1);
        assert!(outline > 0 && outline < all, "{outline} anchors of {all}");
        assert_eq!((pieces, average), (false, true));
    }

    /// The pieces of a stroke whose gradient runs from a stop that mixes a spot ink with process
    /// inks to one of another spot ink show the colors of the two printed over each other. Without
    /// room for their stops they are written without them, with a warning, not as the average color.
    #[test]
    fn a_strokes_pieces_keep_the_overlap_of_two_inks_while_its_stops_fit() {
        let mut doc = Document::new(200.0, 100.0);
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        for name in ["First", "Second"] {
            doc.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(black), global: true, spot: true });
        }
        let ink = |offset, name: &str| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, black) };
        let mixed = GradientStop { plates: Some([0.3, 0.0, 0.0, 0.0]), color: Color::cmyk(0.3, 0.0, 0.0, 1.0), ..ink(0.0, "First") };
        let g = Gradient::new(GradientKind::Linear, vec![mixed, ink(1.0, "Second")]);
        let st = StrokeLayer { paint: Paint::Gradient(Box::new(GradientPaint::new(g))), ..along(4.0) };
        let path = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 60.0));
        let stroked = Node::path(NodeId(0), path, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
        // The stops the pieces show with room for `room`, and whether some were left out.
        let written = |room: usize| {
            let mut w = Writer { piece_stops: room, ..Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0)) };
            w.node(&stroked);
            let warned = |text: &str| w.warnings.iter().any(|x| x == text);
            assert!(warned(GRADIENT_ART) && warned(STOP_MIXES) && !warned(super::super::GRADIENTS), "room for {room}: {:?}", w.warnings);
            assert!(!warned(MIXES_PAST_LIMIT), "room for {room}: {:?}", w.warnings);
            (room - w.piece_stops, warned(MIXES_PAST_PIECE_BUDGET))
        };
        let (all, left_out) = written(MAX_FILE_STOPS);
        assert!(all > 60 && !left_out, "{all} stops");
        assert_eq!(written(all), (all, false));
        let (fewer, left_out) = written(all - 1);
        assert!(fewer < 30 && left_out, "{fewer} of {all} stops");
    }

    /// The mesh patches and piece stops of an opacity mask's art are free again when the mask is
    /// left out at the object limit; those of a symbol's definition, which stays, are not.
    #[test]
    fn art_taken_back_gives_its_patches_and_stops_back() {
        let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        freeform.set_freeform(Freeform {
            points: vec![FreeformPoint::new((30.0, 30.0).into(), RED), FreeformPoint::new((70.0, 50.0).into(), BLUE)],
            ..Default::default()
        });
        let [fill, stroke, last] = [
            AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(freeform)))),
            AppearanceItem::Stroke(along(4.0)),
            AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))),
        ]
        .map(|item| {
            let path = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 60.0));
            Arc::new(Node::path(NodeId(0), path, Appearance { items: vec![item], ..Default::default() }))
        });
        let gradients = Node::group(NodeId(0), vec![fill.clone(), stroke.clone()]);
        let mask = OpacityMask::new(Node::group(NodeId(0), vec![fill, stroke, last]), true);
        let mut doc = Document::new(200.0, 100.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Gradients".into(), art: Arc::new(gradients) });
        let budgets = |w: &Writer| (w.freeform_patches, w.piece_stops);

        let mut roomy = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let full = budgets(&roomy);
        assert!(roomy.mask(&mask));
        let left = budgets(&roomy);
        assert!(left.0 < full.0 && left.1 < full.1, "{left:?} of {full:?}");

        // Room for all but the last object, after both gradients.
        let mut short = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        short.max_objects = roomy.objects - 1;
        assert!(!short.mask(&mask));
        assert!(short.warnings.iter().any(|w| w == GRADIENT_ART), "{:?}", short.warnings);
        assert_eq!(budgets(&short), full);

        let mut defined = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let before = defined.charges();
        assert!(defined.define_symbol("Gradients"));
        defined.give_back(before, "");
        assert_eq!(budgets(&defined), left);
        assert!(defined.gradient_symbols.contains("Gradients") && defined.freeform_symbols.contains("Gradients"));

        // A definition taken out leaves no note of its gradients: written again when they are their
        // average colors, it holds none. Without piece stops the stroke is its outline, which comes
        // after the mesh and doesn't fit.
        let no_stops = || Writer { piece_stops: 0, ..Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0)) };
        let mut whole = no_stops();
        assert!(whole.define_symbol("Gradients") && whole.freeform_symbols.contains("Gradients"));
        let mut again = no_stops();
        again.max_objects = whole.objects - 1;
        assert!(!again.define_symbol("Gradients"));
        assert!(again.warnings.iter().any(|w| w == GRADIENT_ART), "{:?}", again.warnings);
        (again.max_objects, again.freeform_patches) = (usize::MAX, 0);
        assert!(again.define_symbol("Gradients"));
        assert!(again.gradient_symbols.is_empty() && again.freeform_symbols.is_empty());
    }
}
