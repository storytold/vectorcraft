//! Commands backing transform/utility tools: free distort, eyedropper colour sampling, artboard move.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Homography, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::hit::{drawn_transforms, placed_within};
use vectorcraft_doc::live::affine_in_front;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::{Document, Node, NodeKind, OrientedBox, RepeaterExtent, Scaling, SymbolBoxes, TransformedMasks};
use vectorcraft_tools::distort::{affine_of, bounds_by_art, bounds_where_drawn, project_node};

use super::edit::{outermost_once, selected_roots};
use super::oncanvas::{holding, is_drawn, measured_doc};
use super::{
    CommandSpec, NodeId, Result, Session, always, bad, bool_or, check_numbers, check_switches, checked_ids_param, cmd, color_value, f64_or, f64_req,
    find_command, finite_numbers, has_doc, index,
};
use crate::EngineError;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.distort",
            "Free Distort",
            [],
            None,
            "{corners: [[x,y]×4] (TL, TR, BR, BL), from?: [x0,y0,x1,y1] (default: selection bounds; required if exact measurement reaches its work limit), angle?: degrees (counter-clockwise; `from`, or the selection bounds, is then a box in the frame turned by it, as a rotated bounding box is; default 0), drawn?: bool (false; true: the corners and the box are on the canvas, as in object.transform), ids? (an object listed twice is warped once)} projective warp of anchors and handles; an image's four corners go exactly where the warp takes them and its pixels are drawn in perspective between them (an error, and nothing changes, when an image's corners would fold over, fall on one line, cross the warp's horizon or lie too close together for a perspective map); the corners of a type object's or symbol instance's box go exactly where the warp takes them too, and it stays type or an instance, drawn through the warp after any projection it had (the same errors, naming the object); a linked opacity mask's art is warped with its object, an unlinked one stays, except that a graph's marker and column designs take their unlinked masks with them when the graph or an object around it is warped; each warped object's bounding box (the objects inside groups and the art of the masks warped with them too) turns as the warp turns the art at its center (object.resetBoundingBox squares it again); an envelope, a repeat or another live object moves as a whole, with the affine map closest to the warp at the center of the art it draws, symbol art past an envelope's own shape included (the envelope counts by its shape when the box of that art, with 1 pt added on each side, reaches past the warp's horizon). On objects warped by their points (paths, compound paths, groups, and layers), a placed gradient follows the warp at its center, and each freeform gradient point follows the warp at its own place. At or past the horizon, the gradient or point follows the warp at the object's center, or at the corner of its box farthest in front of the horizon when the center is past the horizon too. When the whole box is past the horizon, the gradient stays where it is. The gradient of an object that moves as a whole takes the same map as the object. Corners where the box already stands change nothing and add no undo step.",
            has_doc,
            distort
        ),
        cmd!(
            "paint.sampleColor",
            "Sample Color",
            [],
            None,
            "{color (#rrggbbaa and #rgba are refused), stroke?: bool (default: whichever proxy is active), ids?, meshPoints?: [{id, index | points: [index…]}…] (for a fill, as paint.setFill; a list that names points is refused with `stop`), defaultsOnly?: bool, stop?: index, countIn?: index (needs `stop`; as in paint.editGradient), recolorFreeform?: bool (needs `stop`; true is refused with `countIn`), clearStroke?: bool} sample a color into the chosen fill or stroke for new art and the targeted objects. `ids: []` and `defaultsOnly: true` change only the paint default. `defaultsOnly: true` cannot be combined with `ids`. Without `ids`, a sample also changes only the default while the Live Paint Bucket is active, or for a fill while Shape Builder is active. `clearStroke: true` requires `stroke: false`, `ids: []` and no `stop`, and clears the default stroke after sampling an image into the fill. With `stop`, recolor that stop of the source gradient and the stop that goes with it in each other targeted gradient (`stop` of paint.editGradient with `matching`; from a freeform source, whose points `stop` counts, with `recolorFreeform`, and the stop at the same index in each); solid paints stay, and freeform art takes the color only from a freeform source. With `countIn`, the source is the gradient that it names. `recolorFreeform: true` recolors the stop at the same index in each targeted gradient, freeform art included, and is an error when none has that stop; with false, freeform art stays and `stop` counts as in paint.editGradient with `matching`. Else the source with `ids: []` or `defaultsOnly: true` is the default paint. With objects in `ids`, the source is the topmost fill or stroke of the first object that paint.editGradient edits for those ids (a compound path for its member), whatever tool is active. A nonempty list must resolve to at least one paintable object. Without `ids` or `defaultsOnly: true`, the source is the paint behind the proxy. In a CMYK document an RGB color is stored as CMYK through the color settings, as paint.setFill stores it",
            has_doc,
            sample_color
        ),
        cmd!(
            "eyedropper.setOptions",
            "Eyedropper Options",
            [],
            None,
            "{sampleSize?: 1|3|5 (pixels square averaged when sampling an image: point, 3×3, 5×5), pickUp?, apply?: {appearance?: {transparency?, fill?: {color?, transparency?, overprint?}, stroke?: {color?, transparency?, overprint?, weight?, cap?, join?, miter?, dash?}}, character?, paragraph?} (bools; a bool for a branch sets all of it)} Eyedropper Options, kept in the preferences: what appearance.copyFrom picks up from the clicked object and applies (only attributes in both trees are copied; every fill and stroke attribute copies the whole appearance stack); {} reads them → the options",
            always,
            eyedropper_options
        ),
        cmd!(
            "artboard.move",
            "Move Artboard",
            [],
            None,
            "{index | indices: [index…], dx, dy, moveArt?: bool, matchedArt?: id (additional artwork carried by the first artboard when moveArt is true and copy is false, subject to the same lock protections), copy?: bool, patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), lockedAndHidden?: bool (default: prefs moveLockedWithArtboard)} move artboards (and the art on them: fully inside, within the bleed, or partly on an artboard that holds its center or, its center on none, overlaps it most, the art Alt-drag copies; locked and hidden art, and art also on another locked artboard, only with lockedAndHidden), several in one step (an error when one is locked, or when moving an on-canvas artboard outside the drawing area); `copy` (Alt-drag) leaves them and moves copies, which start unlocked. With moveArt, screen print marks go with their recorded owner artboard even outside its bounds, subject to lockedAndHidden → {index (the first), indices: the artboards moved or the copies, moved: the art moved or the copies}",
            has_doc,
            artboard_move
        ),
    ]
}

// ---------- projective distort ----------

/// A 2D projective transform (homography) mapping the unit square to a quad.
#[derive(Clone, Copy, Debug)]
pub struct Projective {
    m: [f64; 8],
    src: Rect,
    /// Page → the frame `src` is measured in.
    pre: Affine,
}

impl Projective {
    /// Map the corners (TL, TR, BR, BL) of `src`, a box that may be turned, onto the page points `q`.
    pub fn from_box(bx: OrientedBox, q: [Point; 4]) -> Self {
        let src = bx.rect;
        let [p0, p1, p2, p3] = q;
        let (dx1, dx2, dx3) = (p1.x - p2.x, p3.x - p2.x, p0.x - p1.x + p2.x - p3.x);
        let (dy1, dy2, dy3) = (p1.y - p2.y, p3.y - p2.y, p0.y - p1.y + p2.y - p3.y);
        let (g, h) = if dx3.abs() < 1e-12 && dy3.abs() < 1e-12 {
            (0.0, 0.0)
        } else {
            let den = dx1 * dy2 - dx2 * dy1;
            if den.abs() < 1e-12 { (0.0, 0.0) } else { ((dx3 * dy2 - dx2 * dy3) / den, (dx1 * dy3 - dx3 * dy1) / den) }
        };
        let a = p1.x - p0.x + g * p1.x;
        let b = p3.x - p0.x + h * p3.x;
        let d = p1.y - p0.y + g * p1.y;
        let e = p3.y - p0.y + h * p3.y;
        Self { m: [a, b, p0.x, d, e, p0.y, g, h], src, pre: bx.to_doc().inverse() }
    }

    /// The warp of what is stored that gives this warp of what is drawn, with the stored art drawn by `m`.
    fn stored(self, m: Affine) -> Self {
        if m == Affine::IDENTITY {
            return self;
        }
        let [a, b, c, d, e, f, g, h] = self.m;
        let [xx, yx, xy, yy, x0, y0] = m.inverse().as_coeffs();
        let x = |u: f64, v: f64, w: f64| xx * u + xy * v + x0 * w;
        let y = |u: f64, v: f64, w: f64| yx * u + yy * v + y0 * w;
        Self { m: [x(a, d, g), x(b, e, h), x(c, f, 1.0), y(a, d, g), y(b, e, h), y(c, f, 1.0), g, h], src: self.src, pre: self.pre * m }
    }

    /// Whether `p` maps in front of the warp's horizon, on the side the box's own corners are.
    fn in_front(&self, p: Point) -> bool {
        let [.., g, h] = self.m;
        let p = self.pre * p;
        let u = if self.src.width().abs() > 1e-12 { (p.x - self.src.x0) / self.src.width() } else { 0.0 };
        let v = if self.src.height().abs() > 1e-12 { (p.y - self.src.y0) / self.src.height() } else { 0.0 };
        g * u + h * v + 1.0 > 1e-9
    }

    pub fn apply(&self, p: Point) -> Point {
        let [a, b, c, d, e, f, g, h] = self.m;
        let p = self.pre * p;
        let u = if self.src.width().abs() > 1e-12 { (p.x - self.src.x0) / self.src.width() } else { 0.0 };
        let v = if self.src.height().abs() > 1e-12 { (p.y - self.src.y0) / self.src.height() } else { 0.0 };
        let w = g * u + h * v + 1.0;
        let w = if w.abs() < 1e-9 { 1e-9_f64.copysign(w) } else { w };
        Point::new((a * u + b * v + c) / w, (d * u + e * v + f) / w)
    }

    /// Whether the warp is a perspective map rather than an affine one.
    fn is_projective(&self) -> bool {
        let [.., g, h] = self.m;
        g != 0.0 || h != 0.0
    }

    /// The warp as one page-to-page map, which [`Self::apply`] matches in front of the horizon.
    fn homography(&self) -> Homography {
        let [a, b, c, d, e, f, g, h] = self.m;
        let scale = |len: f64| if len.abs() > 1e-12 { 1.0 / len } else { 0.0 };
        let (sx, sy) = (scale(self.src.width()), scale(self.src.height()));
        let to_unit = Affine::new([sx, 0.0, 0.0, sy, -self.src.x0 * sx, -self.src.y0 * sy]) * self.pre;
        Homography([[a, b, c], [d, e, f], [g, h, 1.0]]).then_after(&Homography::from_affine(to_unit))
    }

    /// Affine approximation at a point (for objects that can't be warped: text, images, symbols).
    /// A perspective warp gives its own derivative at `p` in front of its horizon. Its slope changes so
    /// fast beside the horizon that steps of a fixed length would give another one.
    fn affine_near(&self, p: Point) -> Affine {
        if let Some(exact) = self.is_projective().then(|| self.homography().affine_at(p)).flatten() {
            return exact;
        }
        let eps = 1.0;
        let o = self.apply(p);
        let ex = self.apply(p + Vec2::new(eps, 0.0)) - o;
        let ey = self.apply(p + Vec2::new(0.0, eps)) - o;
        let lin = Affine::new([ex.x / eps, ex.y / eps, ey.x / eps, ey.y / eps, 0.0, 0.0]);
        Affine::translate(o.to_vec2()) * lin * Affine::translate(-p.to_vec2())
    }

    /// Affine approximation for a gradient at `p`. A projective warp uses [`affine_in_front`]
    /// to place the gradient using `art` when `p` is at or past the horizon. An affine warp uses
    /// [`Self::affine_near`] directly.
    fn gradient_near(&self, p: Point, art: Option<Rect>) -> Affine {
        if self.is_projective() { affine_in_front(&self.homography(), p, || art) } else { self.affine_near(p) }
    }
}

/// Warp `n`'s anchors and handles; gradients (pinned first if unplaced) follow the warp's affine
/// approximation at their center or use the object's box when the center is at or past the horizon
/// ([`Projective::gradient_near`]). The art of a linked opacity mask is warped with the object it masks,
/// and so is that of any mask in a graph's copy of a design ([`MaskScope`], with `outer` the
/// scope around `n`); another unlinked one stays where it is. Each warped object's bounding-box
/// angle follows the warp's affine approximation at that object's own center before the warp (as for
/// the objects with no editable points); an object with no bounds keeps its angle, and a layer has
/// none. Returns `n`'s geometric bounds before the warp (none for a layer), gathered from its
/// children's so that each subtree is measured once. `measure` gives the bounds, for a warp, of the
/// objects that can be or hold symbol instances: [`distort`] measures the art they draw
/// ([`bounds_for_warp`]).
fn warp_node(
    n: &mut Node,
    pr: &Projective,
    measure: &dyn Fn(&Node, &Projective) -> Option<Rect>,
    warp_child: &dyn Fn(&Node) -> bool,
    outer: MaskScope,
) -> Result<Option<Rect>> {
    let scope = outer.at(n);
    n.pin_gradients();
    // The children before these are left out of a group's or compound path's bounds.
    let skip = n.children().map_or(0, Vec::len) - n.editing_children().len();
    // Type and symbol instances drawn through the warp keep their gradients in their own art.
    let mut projected = false;
    // A layer's children are not measured below, but its own gradients follow the warp too.
    let measured = pr.is_projective() && matches!(n.kind, NodeKind::Layer { .. }) && n.appearance.drawing_gradients().next().is_some();
    let layer_box = if measured { measure(n, pr) } else { None };
    let before = match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            let b = path.bounds();
            *live = None;
            for sp in &mut path.subpaths {
                for a in &mut sp.anchors {
                    a.p = pr.apply(a.p);
                    a.h_in = pr.apply(a.h_in);
                    a.h_out = pr.apply(a.h_out);
                }
            }
            b
        }
        NodeKind::Layer { children, .. } => {
            warp_children(children, pr, measure, warp_child, scope, |_| false)?;
            None
        }
        // A clip group is bounded by its clipping path.
        NodeKind::Group { children, clip: true } => {
            let clip_at = vectorcraft_doc::clipping_path_in(children);
            warp_children(children, pr, measure, warp_child, scope, |i| clip_at == Some(i))?
        }
        NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
            warp_children(children, pr, measure, warp_child, scope, |i| i >= skip)?
        }
        // A replayed image can have a different frame from any of the selected objects.
        // Check the actual corners so a refusal rolls back the whole edit.
        NodeKind::Image(_) => {
            let b = n.geometric_bounds();
            if let Some(q) = n.image_corners() {
                n.set_image_corners(q.map(|p| pr.apply(p))).map_err(|e| unwarpable_error(n.id, Cornered::Image, image_warp_error(e)))?;
            }
            b
        }
        // Type and symbol instances keep their art and are drawn through the warp, after the
        // projection they had ([`project_node`]), so the corners of their box follow it exactly;
        // [`distort`] has checked that the projection stays finite and their corners in front of
        // the horizon.
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } if pr.is_projective() => {
            let b = measure(n, pr);
            projected = project_node(n, &pr.homography());
            b
        }
        _ => {
            // No editable points: the affine approximation (which maps the gradients too).
            let b = measure(n, pr);
            if let Some(b) = b {
                distort_whole(n, affine_at_center(n, b, pr)?, warp_child, outer)?;
            }
            return Ok(b);
        }
    };
    if let Some(b) = before {
        n.bbox_angle = vectorcraft_doc::orient::transformed_angle(n.bbox_angle, pr.affine_near(b.center()));
    }
    if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| scope.moves(m)) {
        warp_node(Arc::make_mut(&mut m.art), pr, measure, &|_| true, scope.mask_art())?;
    }
    if !projected {
        n.appearance.warp_gradients(&|p| pr.gradient_near(p, before.or(layer_box)));
    }
    Ok(before)
}

/// The affine map that moves `n`, an object without editable points measured by `b`, as the warp does at
/// the center of `b`. An error when that center is at or past the warp's horizon, where the warp has no
/// place for it.
fn affine_at_center(n: &Node, b: Rect, pr: &Projective) -> Result<Affine> {
    if !pr.is_projective() {
        return Ok(pr.affine_near(b.center()));
    }
    let why = "cannot be distorted this way: its center would cross the warp's horizon";
    pr.homography().affine_at(b.center()).ok_or_else(|| bad("object.distort", format!("object {} {why}", n.id.0)))
}

/// Replay an affine Free Distort on the peer's own anchors, meshes, and the mask art that follows it.
/// An affine map is the same at every point, so symbol instances are not measured by their art.
pub(super) fn warp_affine_node(n: &mut Node, xf: Affine, warp_child: &dyn Fn(&Node) -> bool) -> Result<()> {
    let [a, d, b, e, c, f] = xf.as_coeffs();
    let pr = Projective { m: [a, b, c, d, e, f, 0.0, 0.0], src: Rect::new(0.0, 0.0, 1.0, 1.0), pre: Affine::IDENTITY };
    warp_node(n, &pr, &|n, _| n.geometric_bounds(), warp_child, MaskScope::default())?;
    Ok(())
}

/// The bounds of `n` whose center places it in the warp `pr`: those of the art it draws, with a
/// blend's own keys where the blend draws them. An envelope counts where it draws the art of its
/// symbol instances, which can be past its own shape. When those bounds, grown by 1 pt, reach past the warp's horizon, every envelope in `n` counts by its own
/// shape.
fn bounds_for_warp(n: &Node, pr: &Projective, symbols: &SymbolBoxes) -> Option<Rect> {
    let placed = placed_within(n);
    let n = placed.as_ref().unwrap_or(n);
    let in_front = |b: &Rect| OrientedBox { angle: 0.0, rect: b.inflate(1.0, 1.0) }.corners().iter().all(|p| pr.in_front(*p));
    bounds_where_drawn(n, symbols).filter(in_front).or_else(|| bounds_by_art(n, symbols))
}

/// Apply the affine approximation to a whole object. Ordinary transforms can flatten images
/// or discard their perspective corners, so check the corners before transforming.
pub(super) fn transform_for_distort(n: &mut Node, xf: Affine, warp_child: &dyn Fn(&Node) -> bool) -> Result<()> {
    distort_whole(n, xf, warp_child, MaskScope::default())
}

/// [`transform_for_distort`] of `n` in the scope `outer`.
fn distort_whole(n: &mut Node, xf: Affine, warp_child: &dyn Fn(&Node) -> bool, outer: MaskScope) -> Result<()> {
    check_affine_images(n, xf, warp_child, outer)?;
    outer.transform(n, xf, Scaling::default().for_edit());
    Ok(())
}

fn check_affine_images(n: &Node, xf: Affine, warp_child: &dyn Fn(&Node) -> bool, outer: MaskScope) -> Result<()> {
    let scope = outer.at(n);
    if let (NodeKind::Image(im), Some(q)) = (&n.kind, n.image_corners()) {
        vectorcraft_doc::image_quad::check_for(im, &q.map(|p| xf * p)).map_err(|e| unwarpable_error(n.id, Cornered::Image, image_warp_error(e)))?;
    }
    // The replay restores protected children. A mask that moves with its object moves all of its
    // own art.
    for child in n.children().into_iter().flatten().filter(|child| warp_child(child)) {
        check_affine_images(child, xf, warp_child, scope)?;
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|mask| scope.moves(mask)) {
        check_affine_images(&mask.art, xf, &|_| true, scope.mask_art())?;
    }
    Ok(())
}

/// Whether the warp from `src` to `q` ([`Projective::from_box`]) takes the corners of `src` to `q`,
/// within a millionth of `q`'s shortest side plus the rounding error of coordinates as far from `q`'s
/// first corner as the others. The warp is solved and measured with `src` and `q` moved to the
/// origin, so coordinates far from it do not widen the allowance.
fn reaches_corners(src: OrientedBox, q: [Point; 4]) -> bool {
    let origin = q[0].to_vec2();
    let q = q.map(|p| p - origin);
    let src = OrientedBox { rect: src.rect - src.rect.origin().to_vec2(), ..src };
    let pr = Projective::from_box(src, q);
    let side = (0..4).map(|i| q[i].distance(q[(i + 1) % 4])).fold(f64::INFINITY, f64::min);
    let far = q.iter().map(|p| p.x.abs().max(p.y.abs())).fold(0.0, f64::max);
    let tol = side * 1e-6 + far * 1e-12;
    side.is_finite() && side > 0.0 && src.corners().iter().zip(q).all(|(c, want)| pr.apply(*c).distance(want) <= tol)
}

/// Warps each of `children`, in `scope`, and returns the union of the pre-warp bounds (`measure`, as
/// in [`warp_node`]) of those `counts` picks by index.
fn warp_children(
    children: &mut [Arc<Node>],
    pr: &Projective,
    measure: &dyn Fn(&Node, &Projective) -> Option<Rect>,
    warp_child: &dyn Fn(&Node) -> bool,
    scope: MaskScope,
    counts: impl Fn(usize) -> bool,
) -> Result<Option<Rect>> {
    children.iter_mut().enumerate().try_fold(None, |acc, (i, c)| {
        let b = if warp_child(c) { warp_node(Arc::make_mut(c), pr, measure, warp_child, scope)? } else { measure(c, pr) };
        Ok(if counts(i) { craft_geom::union_opt(acc, b) } else { acc })
    })
}

fn image_warp_error(e: vectorcraft_doc::image_quad::QuadError) -> Unwarpable {
    use vectorcraft_doc::image_quad::QuadError;
    match e {
        QuadError::NotFinite | QuadError::NotConvex => Unwarpable::NotConvex,
        QuadError::TooNarrow => Unwarpable::TooNarrow,
    }
}

/// The first image, type object or symbol instance in `n` (its children and the art of the opacity
/// masks that follow it, as [`warp_node`] reaches them) whose corners `pr` would fold, collapse or
/// carry past the warp's horizon, or type being edited flat, with why. `symbols` measures the boxes
/// of symbol instances, and `outer` is the scope around `n`.
fn unwarpable(n: &Node, pr: &Projective, symbols: &SymbolBoxes, outer: MaskScope) -> Option<(vectorcraft_doc::NodeId, Cornered, Unwarpable)> {
    if let (Some(q), NodeKind::Image(im)) = (n.image_corners(), &n.kind) {
        if !q.iter().all(|p| pr.in_front(*p)) {
            return Some((n.id, Cornered::Image, Unwarpable::Horizon));
        }
        if let Err(e) = vectorcraft_doc::image_quad::check_for(im, &q.map(|p| pr.apply(p))) {
            return Some((n.id, Cornered::Image, image_warp_error(e)));
        }
    }
    // Type and symbol instances are drawn through the warp ([`warp_node`]): their box's corners
    // must stay in front of its horizon, and the projection they end with must be one that draws.
    if let Some(kind) = Cornered::of(n).filter(|k| *k != Cornered::Image && pr.is_projective()) {
        if kind == Cornered::Type && n.extras().perspective.as_deref().is_some_and(|p| p.editing) {
            return Some((n.id, kind, Unwarpable::EditingFlat));
        }
        if n.drawn_corners(symbols).is_some_and(|q| !q.iter().all(|p| pr.in_front(*p))) {
            return Some((n.id, kind, Unwarpable::Horizon));
        }
        let had = n.extras().perspective.as_deref().and_then(|p| p.homography()).unwrap_or(Homography::IDENTITY);
        let Some(after) = pr.homography().checked_then_after(&had).and_then(|h| Homography::from_array(h.to_array())) else {
            return Some((n.id, kind, Unwarpable::TooNarrow));
        };
        // The map it ends with must place its flat corners by the rules it is drawn with.
        let flat = match n.extras().perspective.is_some() {
            true => {
                let mut flat = n.clone();
                flat.extras_mut().perspective = None;
                flat.drawn_corners(symbols)
            }
            false => n.drawn_corners(symbols),
        };
        if flat.is_some_and(|q| q.iter().any(|p| after.apply(*p).is_none())) {
            return Some((n.id, kind, Unwarpable::Horizon));
        }
    }
    warped_parts(n, outer).into_iter().find_map(|(c, scope)| unwarpable(c, pr, symbols, scope))
}

/// The first image, type object or symbol instance in `n` that [`warp_node`] reaches (its children
/// and the art of the opacity masks that follow it), whose corners follow the warp exactly. `outer`
/// is the scope around `n`.
fn first_cornered(n: &Node, outer: MaskScope) -> Option<(vectorcraft_doc::NodeId, Cornered)> {
    if let Some(kind) = Cornered::of(n) {
        return Some((n.id, kind));
    }
    warped_parts(n, outer).into_iter().find_map(|(c, scope)| first_cornered(c, scope))
}

/// The objects whose corners follow a distort exactly.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cornered {
    Image,
    Type,
    Symbol,
}

impl Cornered {
    fn of(n: &Node) -> Option<Self> {
        match n.kind {
            NodeKind::Image(_) => Some(Self::Image),
            NodeKind::Text(_) => Some(Self::Type),
            NodeKind::SymbolInstance { .. } => Some(Self::Symbol),
            _ => None,
        }
    }

    /// The object's name in an error.
    fn noun(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Type => "type object",
            Self::Symbol => "symbol instance",
        }
    }
}

/// The objects inside `n` that [`warp_node`] warps point by point: the children of layers, groups
/// and compound paths, and the art of an opacity mask that follows those, paths, images, type and
/// symbol instances, each with the scope around it, where `outer` is the scope around `n`. Other
/// objects (blends, envelopes, repeats and the rest) take the warp's affine approximation whole, with
/// their images checked against that approximation when it is applied.
fn warped_parts(n: &Node, outer: MaskScope) -> Vec<(&Node, MaskScope)> {
    let scope = outer.at(n);
    let inside = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. });
    let mask_too = inside || matches!(n.kind, NodeKind::Path { .. } | NodeKind::Image(_) | NodeKind::Text(_) | NodeKind::SymbolInstance { .. });
    let children = n.children().filter(|_| inside).into_iter().flatten().map(|c| (&**c, scope));
    let mask = n.extras().mask.as_deref().filter(|m| mask_too && scope.moves(m)).map(|m| (&*m.art, scope.mask_art()));
    children.chain(mask).collect()
}

/// The error of `command` on image `id`, which is distorted (Perspective Distort or Free Distort)
/// in a way the command cannot keep.
pub(crate) fn distorted_image_error(command: &str, id: vectorcraft_doc::NodeId) -> EngineError {
    bad(command, format!("object {} is an image changed by Perspective Distort or Free Distort, which this command does not work on", id.0))
}

/// Why an image, type object or symbol instance cannot follow the corners of a distort.
#[derive(Clone, Copy)]
enum Unwarpable {
    /// Type is being edited flat in Edit Text.
    EditingFlat,
    /// Its corners would fold over, meet or fall on one line.
    NotConvex,
    /// A corner would cross the warp's horizon.
    Horizon,
    /// Its corners would be too close together for a perspective map to place them.
    TooNarrow,
}

/// The error of `object.distort` when object `id` (`kind`) cannot follow its corners.
fn unwarpable_error(id: vectorcraft_doc::NodeId, kind: Cornered, why: Unwarpable) -> EngineError {
    const C: &str = "object.distort";
    let noun = kind.noun();
    match why {
        Unwarpable::EditingFlat => bad(C, format!("{noun} {} cannot be distorted this way: it is being edited flat in Edit Text", id.0)),
        Unwarpable::NotConvex => bad(C, format!("{noun} {} cannot be distorted this way: its corners would not make a convex shape", id.0)),
        Unwarpable::Horizon => bad(C, format!("{noun} {} cannot be distorted this way: its corners would cross the warp's horizon", id.0)),
        Unwarpable::TooNarrow => {
            bad(C, format!("{noun} {} cannot be distorted this way: its corners would be too close together for a perspective map", id.0))
        }
    }
}

fn infer_distort_bounds<T>(mut roots: impl Iterator<Item = T>, mut measure: impl FnMut(T) -> Result<Option<Rect>>) -> Result<Option<Rect>> {
    roots.try_fold(None, |acc, root| Ok(craft_geom::union_opt(acc, measure(root)?)))
}

#[cfg(test)]
#[test]
fn transform_review_distort_stops_measuring_at_the_first_failed_root() {
    let b = Rect::new(5.0, 6.0, 8.0, 9.0);
    assert_eq!(infer_distort_bounds([None].into_iter(), Ok).unwrap(), None);
    assert_eq!(infer_distort_bounds([None, Some(b)].into_iter(), Ok).unwrap(), Some(b));
    let mut visited = Vec::new();
    let result = infer_distort_bounds(0..4, |id| {
        visited.push(id);
        if id == 1 { Err(bad("object.distort", "work limit")) } else { Ok(Some(b)) }
    });
    assert!(result.is_err());
    assert_eq!(visited, [0, 1]);
}

fn distort(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.distort";
    check_switches(p, &["drawn"], C)?;
    // All four corners or nothing, each exactly [x, y]: nothing malformed is left out.
    let corners: Option<Vec<Point>> = p
        .get("corners")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 4)
        .and_then(|a| a.iter().map(|c| finite_numbers(c).map(|[x, y]| Point::new(x, y))).collect());
    let Some(&[tl, tr, br, bl]) = corners.as_deref() else { return Err(bad(C, "corners must be 4 [x, y] points (TL, TR, BR, BL)")) };
    let given = p.get("ids").is_some_and(|v| !v.is_null());
    let ids = if given { outermost_once(&s.doc()?.doc, checked_ids_param(s, p, "ids", C)?) } else { selected_roots(s)? };
    if ids.is_empty() {
        return Err(bad(C, "nothing to distort"));
    }
    let angle = p.get("angle").filter(|v| !v.is_null()).map(|_| f64_req(p, "angle", C)).transpose()?.map_or(0.0, craft_geom::normalize_deg);
    let supplied_from = p.get("from").filter(|v| !v.is_null());
    let from = supplied_from.or_else(|| p.get("resolvedFrom").filter(|v| s.replaying() && !v.is_null()));
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    // Art that a blend turns is measured with the rounding of the turn.
    let drawn = is_drawn(p);
    let placements: HashMap<_, _> = if drawn { drawn_transforms(&s.doc()?.doc, ids.iter().copied()).into_iter().collect() } else { HashMap::new() };
    let mut turned = !placements.is_empty();
    let src = match from {
        None => {
            let doc = measured_doc(s.doc()?, p, &ids);
            let symbols = doc.symbol_boxes().with_exact_geometry();
            let rect = infer_distort_bounds(ids.iter().filter_map(|id| doc.node(*id)), |n| {
                // A blend's own keys count where it draws them, as in the selection's box.
                let placed = placed_within(n);
                turned |= placed.is_some();
                let b = placed.as_ref().unwrap_or(n).bounds_in_frame(&symbols, to_local, false);
                if symbols.geometric_work_limit_hit() {
                    Err(bad(C, "cannot infer the source box within the bounds work limit. Provide from"))
                } else {
                    Ok(b)
                }
            })?;
            OrientedBox { angle, rect: rect.ok_or_else(|| bad(C, "nothing to distort"))? }
        }
        Some(v) => {
            let [x0, y0, x1, y1] = finite_numbers(v).ok_or_else(|| bad(C, "from must be [x0, y0, x1, y1]"))?;
            OrientedBox { angle, rect: Rect::new(x0, y0, x1, y1) }
        }
    };
    let r = src.rect;
    if !r.width().is_finite() || !r.height().is_finite() || r.width().abs() < 1e-9 || r.height().abs() < 1e-9 {
        return Err(bad(C, "cannot distort a zero-size or non-finite bounding box"));
    }
    if from.is_none() {
        s.note_journal("resolvedFrom", json!([r.x0, r.y0, r.x1, r.y1]));
    }
    let ids_json = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    // Corners that stay where they are change nothing: no edit and no undo step.
    let close = |tolerance| [tl, tr, br, bl].iter().zip(src.corners()).all(|(to, at)| to.distance(at) <= tolerance);
    if close(0.0) {
        return Ok(ids_json);
    }
    if supplied_from.is_none() && close(1e-7) {
        if !turned && from.is_some() {
            let doc = &s.doc()?.doc;
            turned = ids.iter().filter_map(|id| doc.node(*id)).any(|n| placed_within(n).is_some());
        }
        if turned {
            return Ok(ids_json);
        }
    }
    let pr = Projective::from_box(src, [tl, tr, br, bl]);
    // The corners of an image, a type object or a symbol instance follow the handles exactly, so
    // they must stay a convex shape: nothing changes when one would not.
    let doc = s.doc()?.doc.clone();
    // Corners that do not make a convex shape give no perspective map (the warp falls back to an
    // affine one), so such an object cannot follow them.
    if vectorcraft_doc::image_quad::check(&[tl, tr, br, bl]).is_err()
        && let Some((id, kind)) = ids.iter().filter_map(|id| doc.node(*id)).find_map(|n| first_cornered(n, MaskScope::default()))
    {
        return Err(unwarpable_error(id, kind, Unwarpable::NotConvex));
    }
    // Corners so close together that the map falls back to an affine one: the box's corners do
    // not reach the handles, so such an object cannot follow them either.
    if !reaches_corners(src, [tl, tr, br, bl])
        && let Some((id, kind)) = ids.iter().filter_map(|id| doc.node(*id)).find_map(|n| first_cornered(n, MaskScope::default()))
    {
        return Err(unwarpable_error(id, kind, Unwarpable::TooNarrow));
    }
    let symbols = doc.symbol_boxes();
    // With `drawn`, the corners are on the canvas, where a blend can draw a key turned or away from
    // where it is stored: each object's own warp.
    let warp = |id| placements.get(&id).map_or(pr, |m| pr.stored(*m));
    let warps: Vec<(NodeId, Projective)> = ids.iter().map(|id| (*id, warp(*id))).collect();
    if let Some((id, kind, why)) = warps.iter().find_map(|(id, pr)| unwarpable(doc.node(*id)?, pr, &symbols, MaskScope::default())) {
        return Err(unwarpable_error(id, kind, why));
    }
    let transform_mesh = |doc: &Document, id| {
        let n = doc.node(id)?;
        let pr = match &warps[..] {
            [(_, one)] => *one,
            _ if drawn => doc.ancestry(id)?.iter().find_map(|a| warps.iter().find(|(id, _)| id == a)).map_or(pr, |(_, pr)| *pr),
            _ => pr,
        };
        // Whole mesh-bearing groups can replay an affine warp. A projective warp acts on
        // each piece, and a warp of a single piece must not move its whole group.
        let affine_group = !pr.is_projective() && matches!(n.kind, NodeKind::Group { .. }) && doc.ancestry(id)?.iter().any(|id| ids.contains(id));
        if !matches!(n.kind, NodeKind::Mesh(_)) && !affine_group {
            return None;
        }
        n.geometric_bounds().map(|b| (pr.affine_near(b.center()), Scaling::default()))
    };
    let measure = |n: &Node, pr: &Projective| bounds_for_warp(n, pr, &symbols);
    holding(s, ids.iter().copied().filter(|_| drawn), |s| {
        s.edit_with_mesh_effect("Free Distort", super::globaledit::MeshEffect::Distort(&transform_mesh), |d, _| {
            let corners = d.corner_placements(warps.iter().map(|(id, _)| *id));
            for (id, pr) in &warps {
                if let Some(n) = d.node_mut(*id) {
                    // The warp of a whole blend goes to each key alone, so a blend starts its keys here.
                    let placement = corners.get(id).copied().unwrap_or(Affine::IDENTITY);
                    n.start_corner_axes(placement, affine_of(&pr.homography()).map(|a| (a, RepeaterExtent::Whole)));
                    warp_node(n, pr, &measure, &|_| true, MaskScope::default())?;
                }
            }
            Ok(())
        })
    })?;
    Ok(ids_json)
}

// ---------- eyedropper ----------

/// The focal (topmost) fill's attributes the Eyedropper picks up or applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FillAttrs {
    pub color: bool,
    /// Its own opacity and blend mode.
    pub transparency: bool,
    pub overprint: bool,
}

impl FillAttrs {
    pub const ALL: Self = Self { color: true, transparency: true, overprint: true };
    pub const NONE: Self = Self { color: false, transparency: false, overprint: false };
}

impl Default for FillAttrs {
    fn default() -> Self {
        Self::ALL
    }
}

/// The focal (topmost) stroke's attributes the Eyedropper picks up or applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StrokeAttrs {
    pub color: bool,
    /// Its own opacity and blend mode.
    pub transparency: bool,
    pub overprint: bool,
    pub weight: bool,
    pub cap: bool,
    pub join: bool,
    /// The miter limit.
    pub miter: bool,
    /// The dash pattern.
    pub dash: bool,
}

impl StrokeAttrs {
    pub const ALL: Self = Self { color: true, transparency: true, overprint: true, weight: true, cap: true, join: true, miter: true, dash: true };
    pub const NONE: Self =
        Self { color: false, transparency: false, overprint: false, weight: false, cap: false, join: false, miter: false, dash: false };
}

impl Default for StrokeAttrs {
    fn default() -> Self {
        Self::ALL
    }
}

/// Appearance attributes: the object's transparency (opacity and blend mode) and its focal fill and
/// stroke. With every fill and stroke attribute, the whole appearance stack (every fill and stroke,
/// with their effects, and the object's effects) is copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppearanceAttrs {
    pub transparency: bool,
    pub fill: FillAttrs,
    pub stroke: StrokeAttrs,
}

impl Default for AppearanceAttrs {
    fn default() -> Self {
        Self { transparency: true, fill: FillAttrs::ALL, stroke: StrokeAttrs::ALL }
    }
}

/// One of the Eyedropper Options' trees: what it picks up, or what it applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EyedropperAttrs {
    pub appearance: AppearanceAttrs,
    /// Type's character attributes (font, size, leading, tracking…; its paints follow `appearance`).
    pub character: bool,
    /// Type's paragraph attributes.
    pub paragraph: bool,
}

impl Default for EyedropperAttrs {
    fn default() -> Self {
        Self { appearance: Default::default(), character: true, paragraph: true }
    }
}

impl EyedropperAttrs {
    /// No attribute at all.
    pub fn is_empty(&self) -> bool {
        fn any(v: &Value) -> bool {
            match v {
                Value::Bool(b) => *b,
                Value::Object(o) => o.values().any(any),
                _ => false,
            }
        }
        !any(&json!(self))
    }
}

/// Eyedropper Options (stored in the preferences): the raster sample size and what the Eyedropper
/// picks up from the object it clicks and applies to the selection (`appearance.copyFrom`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EyedropperOptions {
    /// Pixels square averaged when sampling an image: 1 (point), 3 or 5.
    pub sample_size: u32,
    pub pick_up: EyedropperAttrs,
    pub apply: EyedropperAttrs,
}

impl Default for EyedropperOptions {
    fn default() -> Self {
        Self { sample_size: 1, pick_up: Default::default(), apply: Default::default() }
    }
}

impl EyedropperOptions {
    /// These options with `sampleSize`, `pickUp` and `apply` from `p` applied: a tree given as an
    /// object sets the flags it names, a bool sets every flag of its branch.
    pub(crate) fn merged(&self, p: &Value) -> std::result::Result<Self, String> {
        let mut v = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if let Some(n) = p.get("sampleSize").filter(|n| !n.is_null()) {
            let n = n.as_u64().filter(|n| matches!(n, 1 | 3 | 5)).ok_or("`sampleSize` must be 1, 3 or 5")?;
            v["sampleSize"] = json!(n);
        }
        for key in ["pickUp", "apply"] {
            if let Some(t) = p.get(key).filter(|t| !t.is_null()) {
                merge_flags(&mut v[key], t, key)?;
            }
        }
        serde_json::from_value(v).map_err(|e| e.to_string())
    }

    /// What one copy takes: the attributes both picked up and applied, with the `pickUp` / `apply`
    /// params of that call merged over the options.
    pub(crate) fn attrs(&self, p: &Value) -> std::result::Result<EyedropperAttrs, String> {
        let o = self.merged(p)?;
        let mut both = json!(o.pick_up);
        and_flags(&mut both, &json!(o.apply));
        serde_json::from_value(both).map_err(|e| e.to_string())
    }
}

/// Set the flags of `dst` named by `src` (`path`: where `dst` is, for errors).
fn merge_flags(dst: &mut Value, src: &Value, path: &str) -> std::result::Result<(), String> {
    match (dst, src) {
        (Value::Bool(d), Value::Bool(b)) => {
            *d = *b;
            Ok(())
        }
        (Value::Object(d), Value::Bool(_)) => d.values_mut().try_for_each(|v| merge_flags(v, src, path)),
        (Value::Object(d), Value::Object(s)) => s.iter().try_for_each(|(k, v)| match d.get_mut(k) {
            Some(dv) => merge_flags(dv, v, &format!("{path}.{k}")),
            None => Err(format!("unknown option `{path}.{k}`")),
        }),
        _ => Err(format!("`{path}` must be a bool or an object of bools")),
    }
}

/// `dst` and `other` flag by flag.
fn and_flags(dst: &mut Value, other: &Value) {
    match (dst, other) {
        (Value::Bool(d), Value::Bool(b)) => *d &= *b,
        (Value::Object(d), Value::Object(o)) => d.iter_mut().for_each(|(k, v)| and_flags(v, &o[k])),
        _ => {}
    }
}

fn eyedropper_options(s: &mut Session, p: &Value) -> Result<Value> {
    s.prefs.eyedropper = s.prefs.eyedropper.merged(p).map_err(|e| bad("eyedropper.setOptions", e))?;
    Ok(json!(s.prefs.eyedropper))
}

pub(super) fn sample_has_empty_ids(p: &Value) -> bool {
    p.get("ids").and_then(Value::as_array).is_some_and(Vec::is_empty)
}

fn sample_color(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "paint.sampleColor";
    let stroke = super::switch_or(p, "stroke", !s.fill_active, C)?;
    let clear_stroke = super::switch_or(p, "clearStroke", false, C)?;
    let ids = p.get("ids");
    let empty_ids = sample_has_empty_ids(p);
    if clear_stroke && (stroke || p.get("stroke") != Some(&Value::Bool(false)) || !empty_ids || p.get("stop").is_some()) {
        return Err(bad(C, "`clearStroke` requires `stroke: false`, `ids: []` and no `stop`"));
    }
    let only = super::switch_or(p, "defaultsOnly", false, C)?;
    if only && ids.is_some_and(|v| !v.is_null()) {
        return Err(bad(C, "`defaultsOnly` cannot be combined with `ids`"));
    }
    for key in ["countIn", "recolorFreeform"] {
        if super::given(p, key).is_some() && p.get("stop").is_none_or(Value::is_null) {
            return Err(bad(C, format!("`{key}` needs a `stop`")));
        }
    }
    // Both default-only forms use the paint command's path that preserves the default
    // against selection inheritance.
    let mut q = super::paint::with_defaults_only(json!({}), only || empty_ids);
    if let Some(ids) = ids.filter(|_| !empty_ids) {
        q["ids"] = ids.clone();
    }
    let c = p.get("color").ok_or_else(|| bad(C, "missing color"))?;
    let id = match p.get("stop") {
        None | Some(Value::Null) => {
            q["color"] = c.clone();
            if stroke { "paint.setStroke" } else { "paint.setFill" }
        }
        Some(v) => {
            let i = v.as_u64().map(index).ok_or_else(|| bad(C, "`stop` must be a stop index"))?;
            // Mesh points have a color each and no stops.
            if super::given(p, "meshPoints").is_some_and(|points| points.as_array().is_none_or(|points| !points.is_empty())) {
                return Err(bad(C, "`meshPoints` cannot be combined with `stop`"));
            }
            let color = super::paint::new_color(s, p, color_value(c).ok_or_else(|| bad(C, format!("bad color {c}")))?);
            q["stroke"] = json!(stroke);
            add_sampled_stop(s, p, &mut q, i, &color)?;
            "paint.editGradient"
        }
    };
    // The paint command notes the points it colors in this command's journal entry, and takes them back from it. The list
    // beside a `stop` is empty, and the edit of a stop takes none.
    if let Some(points) = super::given(p, "meshPoints").filter(|_| id != "paint.editGradient") {
        q["meshPoints"] = points.clone();
    }
    let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.into()))?;
    let result = super::run_checked(s, spec, &q)?;
    if clear_stroke {
        s.paint.choose(false, Paint::None);
    }
    Ok(result)
}

/// Adds to `edit`, a `paint.editGradient` with its targets, the `stop` that gives the sampled `color` to stop `i`. `p` are the
/// params of the sample.
///
/// The points of freeform art take the color when `recolorFreeform` says so, else when the source of the sample is a
/// freeform gradient. A step keeps `recolorFreeform` when the edited gradients are of both sorts, since a replay does not
/// read the paint that the proxy shows. Without it, the source in a replay is the first gradient that the edit changes.
fn add_sampled_stop(s: &mut Session, p: &Value, edit: &mut Value, i: usize, color: &vectorcraft_color::Color) -> Result<()> {
    const C: &str = "paint.sampleColor";
    let count_in = super::index_opt(p, "countIn", C)?;
    let recolor_freeform = super::given(p, "recolorFreeform").map(|_| super::switch_or(p, "recolorFreeform", false, C)).transpose()?;
    if count_in.is_some() && recolor_freeform == Some(true) {
        return Err(bad(C, "`countIn` cannot be combined with `recolorFreeform: true`"));
    }
    let reads_proxy = edit.get("defaultsOnly").is_none() && super::given(p, "ids").is_none();
    let said = recolor_freeform.or(count_in.map(|_| false));
    let replayed = if said.is_none() && reads_proxy && s.replaying() { edited_gradients(s, edit)?.first().copied() } else { None };
    let freeform = match (said, replayed) {
        (Some(freeform), _) => freeform,
        (None, Some((freeform, stops))) => {
            check_sampled_stop(i, stops)?;
            freeform
        }
        (None, None) => {
            let freeform = source_is_freeform(s, p, edit, i)?;
            if reads_proxy && edited_gradients(s, edit)?.iter().any(|(other, _)| *other != freeform) {
                s.note_journal("recolorFreeform", json!(freeform));
            }
            freeform
        }
    };
    let color = vectorcraft_tools::params::color_json(color);
    // The stops of a freeform gradient stand for its points, and no pairs are kept for them: `i` counts in each gradient.
    edit["stop"] = if freeform {
        json!({ "index": i, "color": color, "recolorFreeform": true })
    } else {
        json!({ "index": i, "color": color, "matching": true, "skipFreeform": true })
    };
    if let Some(place) = count_in {
        edit["countIn"] = json!(place);
    }
    if said.is_some() { check_edited_stop(s, edit, freeform, i) } else { Ok(()) }
}

/// Whether `paint` is a freeform gradient.
fn is_freeform(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform)
}

/// The gradients that `edit`, a `paint.editGradient`, changes, in edit order: whether each is a freeform one, and how many of
/// its stops a sample can recolor.
fn edited_gradients(s: &Session, edit: &Value) -> Result<Vec<(bool, usize)>> {
    let gradient = |paint: &Paint| Some((is_freeform(paint), sampled_stop_count(paint)?));
    Ok(super::gradient::edited_paints(s, edit)?.into_iter().filter_map(gradient).collect())
}

/// Refuses stop `i` for a gradient with `n` stops that a sample can recolor when it does not have that stop.
fn check_sampled_stop(i: usize, n: usize) -> Result<()> {
    if i < n { Ok(()) } else { Err(bad("paint.sampleColor", format!("no stop {i} (the gradient has {n})"))) }
}

/// Refuses `edit`, which samples into stop `i`, when no gradient has that stop: none of those that it changes when `i` counts
/// in `each` of them, else the one that `i` counts in.
fn check_edited_stop(s: &Session, edit: &Value, each: bool, i: usize) -> Result<()> {
    let most = if each { edited_gradients(s, edit)?.into_iter().map(|(_, n)| n).max() } else { super::gradient::counted_stop_count(s, edit)? };
    check_sampled_stop(i, most.ok_or_else(|| bad("paint.sampleColor", "no gradient with stops to sample into"))?)
}

/// How many stops of the gradient `paint` a sample can recolor.
fn sampled_stop_count(paint: &Paint) -> Option<usize> {
    let Paint::Gradient(g) = paint else { return None };
    let stops = g.gradient.stops.len();
    // Two stops stand for the point of a freeform gradient that has only one.
    let points = g.freeform.as_ref().map_or(0, |f| f.points.len());
    Some(if g.gradient.kind == GradientKind::Freeform && points > 0 { stops.min(points) } else { stops })
}

/// Whether the source of the sample with the params `p` is a freeform gradient: the default paint (when `edit` has
/// `defaultsOnly`), the paint of the first object in `ids`, or the one that the proxy shows. It is an error when the
/// source has no stop `i`.
fn source_is_freeform(s: &Session, p: &Value, edit: &Value, i: usize) -> Result<bool> {
    const C: &str = "paint.sampleColor";
    let stroke = edit["stroke"] == true;
    let (paint, source) = match given_stop_paint(s, p, stroke)? {
        Some(paint) => (paint, "the paint of the first object targeted by `ids`"),
        None if edit.get("defaultsOnly").is_some() => {
            let paint = if stroke { &s.paint.stroke } else { &s.paint.fill };
            (paint.clone(), "the default paint")
        }
        None => {
            let (fill, stroke_paint) = s.proxy_paints();
            (if stroke { stroke_paint } else { fill }, "the paint behind the proxy")
        }
    };
    let Some(n) = sampled_stop_count(&paint) else {
        return Err(bad(C, format!("{source} is not a gradient")));
    };
    check_sampled_stop(i, n)?;
    Ok(is_freeform(&paint))
}

/// The topmost paint of the chosen kind on the first object that `paint.editGradient` targets
/// for the given `ids`. For type without a row of that kind, read the first run's paint.
/// Returns `None` without named IDs and an error if a nonempty list yields no paintable object.
fn given_stop_paint(s: &Session, p: &Value, stroke: bool) -> Result<Option<Paint>> {
    const C: &str = "paint.sampleColor";
    if p.get("ids").and_then(Value::as_array).is_none_or(Vec::is_empty) {
        return Ok(None);
    }
    let q = json!({ "ids": p.get("ids"), "stroke": stroke });
    let item = super::appearance::item_target(s, &q, C)?.of_kind(s, !stroke);
    let ids = super::appearance::drop_design_art_rows(s, item.targets_for(s, &q, !stroke)?, item, !stroke, C)?;
    let d = &s.doc()?.doc;
    let n = ids.first().and_then(|id| d.node(*id)).ok_or_else(|| bad(C, "no paintable objects in `ids`"))?;
    Ok(Some(super::paint::proxy_paint(n, stroke, None)))
}

// ---------- artboards ----------

fn artboard_move(s: &mut Session, p: &Value) -> Result<Value> {
    let indices = super::panelcmds::artboard_indices(&s.doc()?.doc, p, "artboard.move")?;
    check_numbers(p, &["dx", "dy"], "artboard.move")?;
    check_switches(p, &["moveArt", "copy", "patterns"], "artboard.move")?;
    let dv = Vec2::new(f64_or(p, "dx", 0.0), f64_or(p, "dy", 0.0));
    let move_art = bool_or(p, "moveArt", false);
    let copy = bool_or(p, "copy", false);
    let locked_art = super::panelcmds::locked_and_hidden(s, p, move_art, "artboard.move")?;
    if !copy {
        super::panelcmds::refuse_locked(&s.doc()?.doc, &indices)?;
    }
    for &i in &indices {
        let a = s.doc()?.doc.artboards.get(i).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
        if s.doc()?.doc.artboard_fits_drawing_area(a.rect) && !s.doc()?.doc.artboard_fits_drawing_area(a.rect + dv) {
            return Err(bad("artboard.move", crate::ARTBOARD_OFF_DRAWING_AREA_ERR));
        }
    }
    // Each artboard takes its art once and its own eligible screen print marks group.
    let mut arts = super::panelcmds::artboards_art(s, &indices, move_art, locked_art, !copy)?;
    if move_art
        && !copy
        && let Some(value) = p.get("matchedArt")
    {
        let id = NodeId(value.as_u64().ok_or_else(|| bad("artboard.move", "matchedArt must be an object id"))?);
        let d = &s.doc()?.doc;
        let n = d.node(id).ok_or_else(|| bad("artboard.move", "matchedArt must name existing artwork"))?;
        if n.is_layer() || n.is_ruler_guide() {
            return Err(bad("artboard.move", "matchedArt must name artwork"));
        }
        let locks = d.locked_artboards_except(indices[0]);
        // A group member shares its containing layer object's locked-artboard protection.
        let eligible = d.ancestry(id).is_some_and(|a| a.iter().all(|id| d.node(*id).is_some_and(|n| n.rides_with_artboard(locked_art))))
            && (locked_art || !locks.holds_id(id))
            // Managed members travel only through the group collected for its owner above.
            && d.screen_print_marks_owner(id).is_none();
        if eligible && !arts.iter().any(|(_, art)| art.iter().any(|other| d.ancestry(id).is_some_and(|a| a.contains(other)))) {
            // An object already carried directly or through an ancestor must move only once.
            if let Some((_, art)) = arts.first_mut() {
                art.push(id);
            }
        }
    }
    let ids: Vec<NodeId> = arts.iter().flat_map(|(_, a)| a.iter().copied()).collect();
    let sc = Scaling { patterns: super::object::transform_patterns(s, p, &ids)?, ..Scaling::default() };
    let label = if copy { "Duplicate Artboard" } else { "Move Artboard" };
    if copy {
        super::edit::check_copies(&s.doc()?.doc, &ids)?;
    }
    let transform_mesh = |doc: &Document, id| {
        let ancestors = doc.ancestry(id)?;
        (!copy && ids.iter().any(|id| ancestors.contains(id))).then_some((Affine::translate(dv), sc))
    };
    let (index, moved) = s.edit_with_mesh_effect(label, super::globaledit::MeshEffect::Transform(&transform_mesh), |d, _| {
        // A copy keeps the artboards (and their art) where they are and moves duplicates instead.
        if copy {
            return super::panelcmds::copy_artboards(d, &arts, dv, sc);
        }
        let (mut index, mut moved) = (vec![], vec![]);
        let mut masks = TransformedMasks::default();
        for (i, art) in &arts {
            let a = d.artboards.get_mut(*i).ok_or_else(|| EngineError::Other("no such artboard".into()))?;
            a.rect = a.rect + dv;
            let id = a.id;
            d.move_artboard_guides(id, dv);
            for id in art {
                if let Some(n) = d.node_mut(*id) {
                    n.transform_with(Affine::translate(dv), sc, &mut masks);
                    super::object::keep_pixel_aligned_with(n, sc, &mut masks);
                }
            }
            index.push(*i);
            moved.extend(art.iter().copied());
        }
        Ok((index, moved))
    })?;
    let mut again = json!({ "copy": copy, "moveArt": move_art, "patterns": sc.patterns, "lockedAndHidden": locked_art });
    let matched = p.get("matchedArt").and_then(Value::as_u64).filter(|id| !copy && moved.contains(&NodeId(*id)));
    if let Some(id) = matched {
        again["matchedArt"] = json!(id);
    }
    repeat_artboards(s, &index, dv, again)?;
    Ok(json!({ "index": index.first(), "indices": index, "moved": moved.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// Can `command` move or copy artboards in a way that Transform Again repeats ([`repeat_artboards`])?
pub(crate) fn repeats_artboards(command: &str) -> bool {
    matches!(command, "artboard.move" | "artboard.duplicate" | "object.transformAgain")
}

/// Has Transform Again repeat a move of artboards by `dv` that left them, or their copies, at `index`. `params` are
/// the options of `artboard.move`, with the values that the move used. A move by zero without `copy` leaves the
/// last transform as it was. During a drag, the repeat waits until the drag is committed.
pub(crate) fn repeat_artboards(s: &mut Session, index: &[usize], dv: Vec2, mut params: Value) -> Result<()> {
    let copy = super::switch_or(&params, "copy", false, "artboard.move")?;
    if dv == Vec2::ZERO && !copy {
        return Ok(());
    }
    let in_batch = s.batch_stash.is_some();
    let st = s.doc_mut()?;
    (params["dx"], params["dy"]) = (json!(dv.x), json!(dv.y));
    let ids = index.iter().filter_map(|i| st.doc.artboards.get(*i)).map(|a| a.id).collect();
    let again = crate::ArtboardsAgain::new(st, in_batch, ids, params);
    if let Some(it) = &mut st.interaction {
        it.artboards_again = Some(again.clone());
    }
    let again = crate::LastTransform::Artboards(Box::new(again));
    crate::history::TransformAgain::record_step(st, in_batch, true, Some(again), None);
    Ok(())
}

/// Transform Again after a move or copy of artboards: moves or copies the artboards that the last one left, whatever
/// their places in the list are now. The true or false values in `given` replace the options of the last one. When
/// those artboards have all been deleted, it is an error.
pub(crate) fn artboards_again(s: &mut Session, again: &crate::ArtboardsAgain, given: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let indices: Vec<usize> = again.ids.iter().filter_map(|id| d.artboards.iter().position(|a| a.id == *id)).collect();
    if indices.is_empty() {
        return Err(EngineError::Other(ARTBOARDS_GONE_ERR.into()));
    }
    let mut p = again.params.clone();
    for key in ["copy", "patterns", "lockedAndHidden"] {
        if let Some(on) = given.get(key).filter(|v| v.is_boolean()) {
            p[key] = on.clone();
        }
    }
    // The matched art can have been deleted or moved off the artboards since.
    let matched = p.get("matchedArt").and_then(Value::as_u64).and_then(|id| d.bounds_of(&[NodeId(id)], false));
    let on_board = |b: Rect| indices.iter().filter_map(|i| d.artboards.get(*i)).any(|a| b.overlaps(a.rect));
    if !matched.is_some_and(on_board)
        && let Some(o) = p.as_object_mut()
    {
        o.remove("matchedArt");
    }
    p["indices"] = json!(indices);
    artboard_move(s, &p)
}

/// The error of Transform Again when the artboards of the last artboard move or copy have been deleted.
pub(crate) const ARTBOARDS_GONE_ERR: &str = "the artboards that Transform Again would move have been deleted";
