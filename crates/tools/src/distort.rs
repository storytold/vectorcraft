//! Distortion tools: Width (Shift+W), the Liquify family (Warp Shift+R, Twirl, Pucker, Bloat,
//! Scallop, Crystallize, Wrinkle), Puppet Warp, Perspective Grid (Shift+P) and Perspective
//! Selection (Shift+V).
//!
//! Like every tool they only emit actions. The geometry kernels the engine commands run live here
//! too (so tools, engine and tests share one implementation):
//! - [`liquify`]: deterministic brush deformation of anchors and handles with adaptive subdivision;
//! - [`arap`]: As-Rigid-As-Possible mesh deformation (Igarashi, Moscovich & Hughes 2005) with a
//!   small banded Cholesky solver;
//! - [`perspective`]: the perspective grid model (one/two/three-point) and plane homographies;
//! - [`pathutil`]: arc-length helpers for width points.

pub mod arap;
pub mod liquify;
pub mod pathutil;
pub mod perspective;
mod puppet;
mod width;

use std::sync::Arc;

use craft_geom::{Affine, Homography, Point, Rect, Vec2};
use vectorcraft_doc::live::affine_in_front;
use vectorcraft_doc::{BlendSpec, Document, Node, NodeKind, RepeaterExtent, Scaling, SymbolBoxes};

use crate::Tool;

pub use liquify::LiquifyTool;
pub use perspective::{PerspectiveGridTool, PerspectiveSelectionTool};
pub use puppet::{PinSet, PuppetWarpTool, check_pins_on, mesh_for, mesh_input, rest_and_pins, warp_from_rest};
pub use width::{KEEPS_SIZE, WidthTool, closed_stroke, has_closed_subpath, runs_round, smooth_closed_start, stroke_owner};

/// Create a distortion tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "width" => Box::new(WidthTool::default()),
        "warp" | "twirl" | "pucker" | "bloat" | "scallop" | "crystallize" | "wrinkle" => Box::new(LiquifyTool::new(id)),
        "puppetWarp" => Box::new(PuppetWarpTool::default()),
        "perspectiveGrid" => Box::new(PerspectiveGridTool::default()),
        "perspectiveSelection" => Box::new(PerspectiveSelectionTool::default()),
        _ => return None,
    })
}

/// Map every anchor and handle of `n` and its descendants. Gradients are pinned first if needed
/// and mapped by an affine approximation at their center. Objects without editable points use
/// the approximation at the center of the art they draw, including symbol art from `symbols`.
/// Live shapes become plain paths.
pub fn warp_node_with(n: &mut Node, f: &dyn Fn(Point) -> Point, symbols: &SymbolBoxes) {
    start_warp_corner_axes(n, Affine::IDENTITY, None);
    warp_node(n, f, None, Some(symbols));
}

/// Start corner axes where blends draw the art this tool warp maps. With `h`, type and symbol
/// instances take a projection and keep their masks in place.
pub fn start_warp_corner_axes(n: &mut Node, placement: Affine, h: Option<&Homography>) {
    let by_points = |n: &Node| {
        matches!(n.kind, NodeKind::Path { .. } | NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Blend { .. })
            || h.is_some() && matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
    };
    n.start_corner_axes_in(placement, h.and_then(affine_of).map(|a| (a, RepeaterExtent::Whole)), Some(&by_points));
}

/// [`warp_node_with`] for the projective map `h` (perspective): type and symbol instances keep
/// their flat art and are drawn through `h` (composed with the projection they had). Instances in
/// other objects are measured as [`Node::geometric_bounds`] measures them. Returns
/// `false` and leaves `n` as it is when `h` has a nonfinite entry or a zero denominator
/// everywhere, or when a type or symbol instance's composed projection would be nonfinite.
pub fn project_node(n: &mut Node, h: &Homography) -> bool {
    project_node_with(n, h, None)
}

/// [`project_node`] with the symbol instances in `n` measured by their symbols' art from `symbols`:
/// a live object that holds instances gets the map's approximation at the centre of its art.
pub fn project_node_with(n: &mut Node, h: &Homography, symbols: Option<&SymbolBoxes>) -> bool {
    if h.0.iter().flatten().any(|v| !v.is_finite()) || h.0[2] == [0.0; 3] || !projects_finitely(n, h) {
        return false;
    }
    start_warp_corner_axes(n, Affine::IDENTITY, Some(h));
    warp_node(n, &|p| h.apply(p).unwrap_or(p), Some(h), symbols);
    true
}

/// The affine map represented by `h`. Returns `None` for a converging map, a zero denominator,
/// or nonfinite entries in `h` or the resulting affine map.
pub fn affine_of(h: &Homography) -> Option<Affine> {
    let [[a, c, e], [b, d, f], [g, i, w]] = h.0;
    let is_affine = g == 0.0 && i == 0.0 && w != 0.0 && w.is_finite();
    is_affine.then(|| Affine::new([a / w, b / w, c / w, d / w, e / w, f / w])).filter(Affine::is_finite)
}

/// Whether every type and symbol instance that [`project_node`] reaches in `n` keeps a projection
/// whose entries are all finite.
fn projects_finitely(n: &Node, h: &Homography) -> bool {
    match &n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => {
            let had = n.extras().perspective.as_deref().and_then(|p| p.homography()).unwrap_or(Homography::IDENTITY);
            h.checked_then_after(&had).is_some()
        }
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. } => children.iter().all(|c| projects_finitely(c, h)),
        _ => true,
    }
}

/// The geometric bounds of `n` for an edit in perspective: each symbol instance in it is measured by
/// its art from `symbols`, or as [`Node::geometric_bounds`] measures it when its projection puts part
/// of its art behind the viewer. An envelope has the bounds of its own shape, also where it draws the
/// art of an instance past that shape, and a clip group those of its clipping path.
pub fn bounds_in_perspective(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    bounds_drawn(n, symbols, &|c| is_behind(c, symbols), &mut 0)
}

/// How many objects and anchors [`bounds_before_horizon`] copies to measure the copies of repeats one
/// by one.
const MEASURED_COPIES: usize = 20_000;

/// [`bounds_in_perspective`] that also measures an instance as [`Node::geometric_bounds`] does when `h`
/// maps part of its art beyond the horizon. Each copy that a repeat draws of an instance is measured by
/// its own place, up to [`MEASURED_COPIES`]. In a repeat with more, all copies are measured as the
/// stored instance is.
fn bounds_before_horizon(n: &Node, symbols: &SymbolBoxes, h: &Homography) -> Option<Rect> {
    let is_past = |c: &Node| {
        matches!(c.kind, NodeKind::SymbolInstance { .. })
            && c.projected_corners(symbols).is_none_or(|corners| corners.into_iter().any(|p| h.apply(p).is_none()))
    };
    let mut room = MEASURED_COPIES;
    bounds_drawn(n, symbols, &is_past, &mut room)
}

/// [`bounds_in_perspective`] with the symbol instances that `left_out` holds for measured as
/// [`Node::geometric_bounds`] measures them. `left_out` is asked for each copy of an instance in a
/// repeat while `room` has enough objects and anchors left for the copies, and for the stored instance
/// otherwise.
fn bounds_drawn(n: &Node, symbols: &SymbolBoxes, left_out: &dyn Fn(&Node) -> bool, room: &mut usize) -> Option<Rect> {
    if let Some(copies) = copies_to_measure(n, symbols.document(), room) {
        return copies.iter().fold(None, |acc, c| craft_geom::union_opt(acc, bounds_drawn(c, symbols, left_out, room)));
    }
    if let Some(members) = drawn_members(n) {
        let spine = blend_spine(n).and_then(|(path, _)| path.bounds());
        return members.fold(spine, |acc, c| craft_geom::union_opt(acc, bounds_drawn(c, symbols, left_out, room)));
    }
    if matches!(n.kind, NodeKind::Envelope { .. }) { n.geometric_bounds() } else { bounds_without_art(n, symbols, left_out) }
}

/// The copies that `n` draws when it is a repeat of symbol instances, with the objects and anchors in
/// them taken from `room`. `None` for any other object and when `room` has fewer left.
fn copies_to_measure(n: &Node, doc: &Document, room: &mut usize) -> Option<Vec<Node>> {
    let NodeKind::Repeat(repeat) = &n.kind else { return None };
    if *room == 0 {
        return None;
    }
    let mut instances = false;
    n.walk(&mut |c| instances |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    let size = objects_and_anchors(n);
    if !instances || size > *room {
        return None;
    }
    let needed = repeat.transforms(Some(doc)).len().saturating_mul(size);
    *room = room.checked_sub(needed)?;
    Some(repeat.expand(Some(doc)))
}

/// Count stored objects and anchors, including Intertwine areas, members, and opacity masks.
/// A byte of text counts as an anchor.
fn objects_and_anchors(n: &Node) -> usize {
    let text = if let NodeKind::Text(t) = &n.kind { vectorcraft_doc::live::type_size(t) } else { 0 };
    let areas: usize = vectorcraft_doc::intertwine::tier_areas(n).map(|(_, path)| path.anchor_count()).sum();
    let mask = n.extras().mask.as_deref().map_or(0, |m| objects_and_anchors(&m.art));
    let members: usize = n.children().into_iter().flatten().map(|c| objects_and_anchors(c)).sum();
    1 + n.own_anchors() + text + areas + mask + members
}

/// The members whose drawn art is what `n` draws, for a group or layer without a clipping path, a
/// compound path, a blend (which draws along its [`blend_spine`] as well) and an Intertwine group:
/// the ones [`Node::geometric_bounds`] measures. `None` for a clip group, which is measured by its
/// clipping path, and for an object measured as a whole.
fn drawn_members(n: &Node) -> Option<impl Iterator<Item = &Arc<Node>>> {
    let holds = matches!(
        n.kind,
        NodeKind::Layer { clip: false, .. }
            | NodeKind::Group { clip: false, .. }
            | NodeKind::Compound { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Intertwine { .. }
    );
    holds.then(|| n.editing_children().iter().filter(move |c| c.visible || !n.is_layer()))
}

/// The spine a blend with a spine of its own draws along, with the anchor of it each key object sits
/// on: its stored spine with those anchors moved to the key objects. That is the stored spine as it is
/// when the blend cannot be laid out. `None` with fewer than two key objects, which have no steps.
fn blend_spine(n: &Node) -> Option<(craft_geom::PathData, Vec<u32>)> {
    let NodeKind::Blend { children, spec } = &n.kind else { return None };
    spine_of(children, spec)
}

/// [`blend_spine`] of a blend of `children`.
fn spine_of(children: &[Arc<Node>], spec: &BlendSpec) -> Option<(craft_geom::PathData, Vec<u32>)> {
    let stored = spec.spine.as_ref().filter(|_| !spec.no_spine && children.len() > 1)?;
    Some(match vectorcraft_doc::blend::pin_spine_for_edit(children, spec) {
        Some(drawn) => (drawn.path, drawn.anchors.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect()),
        None => (stored.clone(), spec.key_anchors.clone()),
    })
}

/// The stored spine of a blend with fewer than two key objects and the anchors for them, which the
/// blend keeps for the key objects it gets later. `None` when `h` maps part of that spine beyond the
/// horizon, where it has no place.
fn unused_spine(n: &Node, h: &Homography) -> Option<(craft_geom::PathData, Vec<u32>)> {
    let NodeKind::Blend { children, spec } = &n.kind else { return None };
    let stored = spec.spine.as_ref().filter(|_| !spec.no_spine && children.len() < 2)?;
    let mut points = vec![];
    collect_path(stored, &mut points);
    points.iter().all(|p| h.apply(*p).is_some()).then(|| (stored.clone(), spec.key_anchors.clone()))
}

/// The corners of `b`: top left, top right, bottom right, bottom left.
fn rect_corners(b: Rect) -> [Point; 4] {
    [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from)
}

/// The geometric bounds of `n` as the source box of Free Distort measures them: [`bounds_in_perspective`]
/// with a blend's own spine where it is stored.
pub fn bounds_by_art(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    bounds_without_art(n, symbols, &|c| is_behind(c, symbols))
}

/// [`bounds_by_art`] with each envelope in `n` measured where it draws the art of its symbol instances,
/// which can be past its own shape ([`Node::drawn_geometric_bounds_with`]).
pub fn bounds_where_drawn(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    without_art(n, symbols, &|c| is_behind(c, symbols), |n| n.drawn_geometric_bounds_with(symbols))
}

/// The box of what `n` draws, for an object that a warp moves as a whole: [`bounds_where_drawn`] with
/// the key objects of each blend in `n` where the blend draws them.
fn bounds_as_whole(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    let placed = vectorcraft_doc::hit::placed_within(n);
    bounds_where_drawn(placed.as_ref().unwrap_or(n), symbols)
}

/// The geometric bounds of `n` with each symbol instance in it measured by its art from `symbols`, or as
/// [`Node::geometric_bounds`] measures it where `left_out` holds for it.
fn bounds_without_art(n: &Node, symbols: &SymbolBoxes, left_out: &dyn Fn(&Node) -> bool) -> Option<Rect> {
    without_art(n, symbols, left_out, |n| n.geometric_bounds_with(symbols))
}

/// What `measure` gives for `n` when the symbol instances in it that `left_out` holds for have no art
/// in `symbols`.
fn without_art(n: &Node, symbols: &SymbolBoxes, left_out: &dyn Fn(&Node) -> bool, measure: impl FnOnce(&Node) -> Option<Rect>) -> Option<Rect> {
    let mut any = false;
    n.walk(&mut |c| any |= left_out(c));
    if !any {
        return measure(n);
    }
    // An instance of a symbol the document does not have is measured as `Node::geometric_bounds`
    // measures every instance.
    let mut missing = String::from("?");
    while symbols.symbol(&missing).is_some() {
        missing.push('?');
    }
    let mut n = n.clone();
    leave_out_art(&mut n, left_out, &missing, symbols);
    measure(&n)
}

/// Whether `n` is a symbol instance whose projection puts part of its art behind the viewer.
fn is_behind(n: &Node, symbols: &SymbolBoxes) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.projection().is_some() && n.projected_corners(symbols).is_none()
}

/// Makes the symbol instances in `n` that `left_out` holds for instances of the symbol `missing`. They
/// keep the name that a Repeater's template in the document of `symbols` finds them by, an instance of a
/// symbol's variant the symbol's.
fn leave_out_art(n: &mut Node, left_out: &dyn Fn(&Node) -> bool, missing: &str, symbols: &SymbolBoxes) {
    if left_out(n) {
        n.name = vectorcraft_doc::repeater_template::template_name_in(n, |symbol| symbols.base_symbol(symbol)).map(str::to_string);
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = missing.into();
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        leave_out_art(Arc::make_mut(c), left_out, missing, symbols);
    }
}

/// The bounds [`warp_node`] measures `n` by: [`bounds_in_perspective`] for a projection and
/// [`bounds_as_whole`] for another map, or [`Node::geometric_bounds`] without `symbols`.
fn bounds_to_warp(n: &Node, projects: bool, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
    match symbols {
        Some(symbols) if projects => bounds_in_perspective(n, symbols),
        Some(symbols) => bounds_as_whole(n, symbols),
        None => n.geometric_bounds(),
    }
}

/// Apply the point map `f`, which is the projection `h` where one is given ([`warp_node_with`],
/// [`project_node_with`]).
fn warp_node(n: &mut Node, f: &dyn Fn(Point) -> Point, h: Option<&Homography>, symbols: Option<&SymbolBoxes>) {
    if let Some(h) = h
        && matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
    {
        let mut extras = n.extras_mut();
        let rec = extras.perspective.get_or_insert_with(Default::default);
        let had = rec.homography().unwrap_or(Homography::IDENTITY);
        if let Some(c) = h.checked_then_after(&had) {
            rec.projection = Some(c.to_array());
        }
        return;
    }
    let bounds = bounds_to_warp(n, h.is_some(), symbols);
    // Finite-difference step: 5% of the object (at least half a point).
    let eps = bounds.map_or(0.5, |b| (b.width().max(b.height()) * 0.05).max(0.5));
    // A step from a point in front of the viewer can reach past the horizon, so a projection gives
    // its own derivative there. A gradient placed past the horizon goes with the art in front of it.
    let near = |p: Point| h.map_or_else(|| affine_near(f, p, eps), |h| affine_in_front(h, p, || bounds));
    n.pin_gradients();
    // The steps follow the spine onto the plane. A puppet mesh does not cover the spine.
    let spine = h.and_then(|h| blend_spine(n).or_else(|| unused_spine(n, h)));
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            warp_path(path, f);
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
            for c in children.iter_mut() {
                warp_node(Arc::make_mut(c), f, h, symbols);
            }
        }
        NodeKind::Blend { children, spec } => {
            for c in children.iter_mut() {
                warp_node(Arc::make_mut(c), f, h, symbols);
            }
            if let Some((mut path, key_anchors)) = spine {
                warp_path(&mut path, f);
                spec.spine = Some(path);
                spec.key_anchors = key_anchors;
                // The center of a key object's box on the page is not where the center of its flat box
                // projects to. The stored anchors go where the blend draws them.
                if let Some((path, key_anchors)) = spine_of(children, spec) {
                    spec.spine = Some(path);
                    spec.key_anchors = key_anchors;
                }
            }
        }
        _ => {
            if let Some(b) = bounds {
                let a = if h.is_some() { near(b.center()) } else { affine_in_box(f, b) };
                n.transform(a, Scaling::default().for_edit());
            }
            return;
        }
    }
    n.appearance.warp_gradients(&near);
}

/// A box side at most this long (points) is too short to measure the slope of a map along it.
const FLAT_SIDE: f64 = 1e-6;

/// The affine approximation of `f` at the center of `bounds`, measured inside `bounds`: a mesh need not
/// cover what is outside. Along a side of at most [`FLAT_SIDE`] there is nothing to measure, so that axis
/// keeps its scale and turns with the other one.
fn affine_in_box(f: &dyn Fn(Point) -> Point, bounds: Rect) -> Affine {
    let c = bounds.center();
    let slope = |size: f64, axis: Vec2| {
        let step = axis * (size * 0.05).max(0.5).min(size * 0.5);
        (size > FLAT_SIDE).then(|| (f(c + step) - f(c - step)) / (2.0 * step.hypot()))
    };
    let (x, y) = (Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0));
    // A map that takes a whole side to one point gives no direction to turn to.
    let unit = |v: Vec2, unturned: Vec2| if v.hypot() > 1e-9 { v.normalize() } else { unturned };
    let (ex, ey) = match (slope(bounds.width(), x), slope(bounds.height(), y)) {
        (Some(ex), Some(ey)) => (ex, ey),
        (Some(ex), None) => {
            let along = unit(ex, x);
            (ex, Vec2::new(-along.y, along.x))
        }
        (None, Some(ey)) => {
            let along = unit(ey, y);
            (Vec2::new(along.y, -along.x), ey)
        }
        (None, None) => (x, y),
    };
    Affine::translate(f(c).to_vec2()) * Affine::new([ex.x, ex.y, ey.x, ey.y, 0.0, 0.0]) * Affine::translate(-c.to_vec2())
}

/// Apply a point map to every anchor and handle of `path`.
fn warp_path(path: &mut craft_geom::PathData, f: &dyn Fn(Point) -> Point) {
    for a in path.subpaths.iter_mut().flat_map(|sp| sp.anchors.iter_mut()) {
        a.p = f(a.p);
        a.h_in = f(a.h_in);
        a.h_out = f(a.h_out);
    }
}

pub use vectorcraft_doc::live::affine_near;

/// The points that [`project_node_with`] needs in front of the viewer. That is every anchor and handle
/// it maps, those of blend spines, hidden objects and the clipped art of clip groups included: a point
/// beyond the horizon has no place on the plane, drawn or not. The spine of a blend with a single key
/// object is left out, because it places no steps. The objects it moves as a whole count by the four
/// corners of a box around what they draw: type and symbol instances by those of their own box
/// ([`Node::projected_corners`]), images and placed documents by those of their frame, others by those
/// of [`bounds_in_perspective`]. Type that Edit Text shows flat counts by the projection it keeps. What
/// an envelope, a repeat or an Intertwine group is made from is left out.
pub fn collect_points_with(n: &Node, symbols: &SymbolBoxes, out: &mut Vec<Point>) {
    if let Some((spine, _)) = blend_spine(n) {
        collect_path(&spine, out);
    }
    match &n.kind {
        NodeKind::Path { path, .. } => collect_path(path, out),
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. } => {
            for c in children {
                collect_points_with(c, symbols, out);
            }
        }
        // Edit Text shows type flat, and its projection still maps with the plane.
        NodeKind::Text(_) if n.extras().perspective.as_deref().is_some_and(|p| p.editing) => {
            let mut shown = n.clone();
            if let Some(p) = shown.extras_mut().perspective.as_deref_mut() {
                p.editing = false;
            }
            collect_points_with(&shown, symbols, out);
        }
        _ => out.extend(plane_corners(n, symbols).into_iter().flatten()),
    }
}

/// The page points that stand for `n` on a plane when it is moved as a whole. Type and a symbol
/// instance count by the corners of their own box through their projection
/// ([`Node::projected_corners`]), or by those of their [`Node::geometric_bounds`] when the projection
/// puts part of that box behind the viewer. An image and a placed document count by the corners of
/// their frame, turned or slanted with it, and other objects by those of [`bounds_in_perspective`].
fn plane_corners(n: &Node, symbols: &SymbolBoxes) -> Option<[Point; 4]> {
    match &n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => n.projected_corners(symbols).or_else(|| n.geometric_bounds().map(rect_corners)),
        NodeKind::Image(_) => n.image_corners(),
        NodeKind::PlacedDocument(p) => Some(p.corners()),
        _ => bounds_in_perspective(n, symbols).map(rect_corners),
    }
}

/// The points of [`collect_points_with`] apart for each object in `n` that is mapped on its own, in the
/// same order: an entry for the spine a blend draws along, and one for each object that is not a layer,
/// a group, a compound path or a blend.
pub fn points_by_member(n: &Node, symbols: &SymbolBoxes) -> Vec<Vec<Point>> {
    let mut points = vec![];
    match &n.kind {
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. } => {
            let spine = blend_spine(n).map(|(spine, _)| {
                collect_path(&spine, &mut points);
                points
            });
            spine.into_iter().chain(children.iter().flat_map(|c| points_by_member(c, symbols))).collect()
        }
        _ => {
            collect_points_with(n, symbols, &mut points);
            vec![points]
        }
    }
}

/// Every anchor and handle position of `path`.
fn collect_path(path: &craft_geom::PathData, out: &mut Vec<Point>) {
    out.extend(path.subpaths.iter().flat_map(|sp| &sp.anchors).flat_map(|a| [a.p, a.h_in, a.h_out]));
}

/// Selection blue used by the distortion tool overlays.
pub(crate) const BLUE: [u8; 3] = [0x4a, 0x7c, 0xff];

/// A small diamond polygon at `p` (half-diagonal `r`).
pub(crate) fn diamond(p: Point, r: f64) -> craft_geom::BezPath {
    crate::xform::polygon(&[Point::new(p.x, p.y - r), Point::new(p.x + r, p.y), Point::new(p.x, p.y + r), Point::new(p.x - r, p.y)], true)
}

/// A circle / ellipse outline for brush feedback.
pub(crate) fn ellipse_path(c: Point, rx: f64, ry: f64, angle_deg: f64) -> craft_geom::BezPath {
    use craft_geom::Shape;
    let e = craft_geom::kurbo::Ellipse::new(c, (rx.max(0.01), ry.max(0.01)), angle_deg.to_radians());
    e.to_path(0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{PathData, shapes};
    use vectorcraft_color::{Gradient, GradientPaint, Paint};
    use vectorcraft_doc::Appearance;

    #[test]
    fn warping_a_legacy_top_object_envelope_turns_its_contents() {
        use vectorcraft_doc::EnvelopeKind;
        use vectorcraft_doc::live::{EnvelopeMap, EnvelopeOptions};

        let path = shapes::rectangle(Rect::new(10.0, 20.0, 80.0, 60.0));
        let content = Arc::new(Node::path(vectorcraft_doc::NodeId(1), path.clone(), Appearance::default_art()));
        let kind = NodeKind::Envelope {
            content: vec![content],
            kind: Box::new(EnvelopeKind::TopObject { path, corners: None, axes: None }),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
        };
        let before = Node::new(vectorcraft_doc::NodeId(2), kind);
        let mut turned = before.clone();
        let turn = Affine::new([-1.0, 0.0, 0.0, -1.0, 90.0, 80.0]);
        warp_node_with(&mut turned, &|p| turn * p, &Document::new(100.0, 100.0).symbol_boxes());
        let want = turn * EnvelopeMap::of(&before).unwrap().at(0.0, 0.0);
        let got = EnvelopeMap::of(&turned).unwrap().at(0.0, 0.0);
        assert!(got.distance(want) < 1e-6, "{got:?} should follow the corner to {want:?}");
    }

    #[test]
    fn create_covers_all_distort_tools() {
        for id in [
            "width",
            "warp",
            "twirl",
            "pucker",
            "bloat",
            "scallop",
            "crystallize",
            "wrinkle",
            "puppetWarp",
            "perspectiveGrid",
            "perspectiveSelection",
        ] {
            assert_eq!(create(id).map(|t| t.id()), Some(id));
        }
        assert!(create("pen").is_none());
    }

    /// Only the instance whose art is behind the viewer is measured as the 20 pt square. The instance
    /// beside it in a group is measured by its art.
    #[test]
    fn an_instance_behind_the_viewer_leaves_the_measure_of_the_others() {
        use vectorcraft_doc::Symbol;
        let mut d = Document::new(800.0, 600.0);
        // The symbol "?" has the name the measurement would give an instance without art.
        for (name, art) in [("Long", Rect::new(-10.0, -10.0, 300.0, 10.0)), ("?", Rect::new(40.0, 50.0, 80.0, 90.0))] {
            let art = Node::path(d.alloc_id(), shapes::rectangle(art), Appearance::default_art());
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let [mut behind, beside] =
            ["Long", "?"].map(|symbol| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
        // Points right of x = 100 are behind the viewer.
        let h = Homography::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.01, 0.0, 1.0]).unwrap();
        assert!(project_node(&mut behind, &h));
        let symbols = d.symbol_boxes();
        assert!(behind.projected_corners(&symbols).is_none());
        let square = behind.geometric_bounds().unwrap();
        assert_eq!(bounds_in_perspective(&behind, &symbols), Some(square));
        let want = square.union(Rect::new(40.0, 50.0, 80.0, 90.0));
        let group = Node::group(vectorcraft_doc::NodeId(900), vec![Arc::new(behind), Arc::new(beside)]);
        assert_eq!(bounds_in_perspective(&group, &symbols), Some(want));
        let nested = Node::group(vectorcraft_doc::NodeId(901), vec![Arc::new(group)]);
        assert_eq!(bounds_in_perspective(&nested, &symbols), Some(want));
    }

    /// Of the two copies in a mirror repeat, only the one whose art reaches past the horizon is measured
    /// as the 20 pt square, whether it is the stored instance or the mirrored copy. Without room to
    /// measure the copies, the stored instance decides for both.
    #[test]
    fn a_copy_past_the_horizon_leaves_the_measure_of_the_other_copy() {
        // Points right of x = 220 are behind the viewer.
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0 / 220.0, 0.0, 1.0]]);
        // The copies are mirrored across x = 150. The left one draws its art at 55 to 110 and the right
        // one at 190 to 245, with its square at 190 to 210.
        for (x, art, by_stored) in [(100.0, (-45.0, 10.0), (55.0, 245.0)), (200.0, (-10.0, 45.0), (90.0, 210.0))] {
            let mut d = Document::new(400.0, 200.0);
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(art.0, -10.0, art.1, 10.0)), Appearance::default_art());
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
            let instance = NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((x, 50.0)) };
            let source = vec![Arc::new(Node::new(d.alloc_id(), instance))];
            let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: Point::new(150.0, 50.0) };
            let n = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { source, kind }));
            let symbols = d.symbol_boxes();
            let close = |got: Option<Rect>, (x0, x1): (f64, f64)| {
                let got = got.unwrap();
                let far = got.origin().distance(Point::new(x0, 40.0)).max(Point::new(got.x1, got.y1).distance(Point::new(x1, 60.0)));
                assert!(far < 1e-6, "stored at {x}: {got:?}, not {x0} to {x1}");
            };
            close(bounds_before_horizon(&n, &symbols, &h), (55.0, 210.0));
            let is_past = |c: &Node| c.projected_corners(&symbols).is_some_and(|q| q.into_iter().any(|p| h.apply(p).is_none()));
            // The repeat holds two objects, so its two copies take room for four.
            for left in [0, 1, 3] {
                let mut room = left;
                close(bounds_drawn(&n, &symbols, &is_past, &mut room), by_stored);
                assert_eq!(room, left, "nothing is measured one by one");
            }
        }
    }

    #[test]
    fn nested_repeats_share_the_remaining_measurement_room() {
        use std::cell::Cell;
        use vectorcraft_doc::{RepeatKind, RepeatSpec};

        let mut d = Document::new(400.0, 200.0);
        let art = shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0));
        let art = Arc::new(Node::path(d.alloc_id(), art, Appearance::default_art()));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
        let instance = NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((100.0, 50.0)) };
        let instance = Node::new(d.alloc_id(), instance);
        let mut mirror = |source, angle, center| {
            Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { source: vec![Arc::new(source)], kind: RepeatKind::Mirror { angle, center } }))
        };
        let inner = mirror(instance, 90.0, Point::new(150.0, 50.0));
        let outer = mirror(inner, 0.0, Point::new(150.0, 100.0));

        // The two outer copies cost six. The four left cover only one inner repeat.
        let mut room = 10;
        let visits = [Cell::new(0), Cell::new(0)];
        let left_out = |n: &Node| {
            if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
                let half = usize::from((*xf * Point::ZERO).y > 100.0);
                visits[half].set(visits[half].get() + 1);
            }
            false
        };
        assert!(bounds_drawn(&outer, &d.symbol_boxes(), &left_out, &mut room).is_some());
        // The first inner repeat visits both copies. The second visits only its stored instance.
        assert_eq!(visits.map(Cell::into_inner), [2, 1]);
        assert_eq!(room, 0);
    }

    #[test]
    fn a_repeat_with_large_type_or_intertwine_areas_uses_the_stored_instance_measure() {
        let mut d = Document::new(400.0, 200.0);
        let art = shapes::rectangle(Rect::new(-45.0, -10.0, 10.0, 10.0));
        let art = Arc::new(Node::path(d.alloc_id(), art, Appearance::default_art()));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
        let instance = NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((100.0, 50.0)) };
        let instance = Arc::new(Node::new(d.alloc_id(), instance));

        let size = MEASURED_COPIES / 2;
        let text = vectorcraft_doc::TextObject::point(Point::new(150.0, 50.0), &" ".repeat(size), Default::default());
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let points: Vec<_> = (0..size).map(|i| Point::new(140.0 + i as f64 / 1000.0, 45.0 + (i % 2) as f64)).collect();
        let area = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        let path = shapes::rectangle(Rect::new(140.0, 40.0, 160.0, 60.0));
        let mut member = Node::path(d.alloc_id(), path, Appearance::default_art());
        member.extras_mut().intertwine = Some(Box::new(area));
        let intertwine = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(member)] });

        for beside in [text, intertwine] {
            let source = vec![instance.clone(), Arc::new(beside)];
            let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: Point::new(150.0, 50.0) };
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { source, kind }));
            let symbols = d.symbol_boxes();
            // Only the mirrored instance's art reaches past x = 220.
            let is_past = |n: &Node| {
                matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.projected_corners(&symbols).is_some_and(|q| q.iter().any(|p| p.x > 220.0))
            };
            let mut room = MEASURED_COPIES;
            let measured = bounds_drawn(&repeat, &symbols, &is_past, &mut room);
            assert_eq!(measured, repeat.geometric_bounds_with(&symbols));
            assert_eq!(room, MEASURED_COPIES);
        }
    }

    /// An unnamed instance of a symbol's variant that is measured without its art keeps the name of the
    /// symbol, which a Repeater's template finds it by.
    #[test]
    fn an_instance_of_a_variant_left_out_keeps_the_name_of_its_symbol() {
        use vectorcraft_doc::{SYMBOL_VARIANTS, Symbol};
        let mut d = Document::new(800.0, 600.0);
        for name in ["Base", "Changed"] {
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            d.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        }
        d.unknown.insert(SYMBOL_VARIANTS.into(), serde_json::json!({"Changed": {"of": "Base", "swaps": []}}));
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Changed".into(), xf: Affine::IDENTITY });
        leave_out_art(&mut n, &|_| true, "?", &d.symbol_boxes());
        assert_eq!(n.name.as_deref(), Some("Base"));
    }

    /// An instance measured without its art keeps the name a Template Repeater matches it by: its own,
    /// else its symbol's, which for a variant is the name of the base symbol.
    #[test]
    fn an_instance_without_its_art_keeps_its_template_name() {
        use vectorcraft_doc::{Symbol, SymbolVariant};
        let mut d = Document::new(100.0, 100.0);
        for name in ["Card", "Card variant"] {
            let art = Node::group(d.alloc_id(), vec![]);
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        d.set_symbol_variant("Card variant", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        for (symbol, own, want) in [("Card", None, "Card"), ("Card variant", None, "Card"), ("Card variant", Some("Ace"), "Ace")] {
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            n.name = own.map(str::to_string);
            leave_out_art(&mut n, &|_| true, "?", &d.symbol_boxes());
            assert_eq!(n.name.as_deref(), Some(want), "{symbol} {own:?}");
            assert!(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "?"));
        }
    }

    /// Many instances that each draw a variant of one symbol, measured without their art, take the name of the
    /// symbol with one read of the document's symbols.
    #[test]
    fn many_variants_left_out_are_named_with_one_read_of_the_symbols() {
        use vectorcraft_doc::{Symbol, SymbolVariant, symbols_read};
        const COUNT: usize = 100;
        let mut d = Document::new(100.0, 100.0);
        let art = Arc::new(Node::group(d.alloc_id(), vec![]));
        let mut instances = vec![];
        for i in 0..COUNT {
            let name = format!("Card {i}");
            d.symbols.push(Symbol { dynamic: true, name: name.clone(), art: art.clone() });
            d.set_symbol_variant(&name, Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
            instances.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY })));
        }
        // The base symbol is the last one, so that a search for it passes all the others.
        d.symbols.push(Symbol { dynamic: true, name: "Card".into(), art });
        let mut group = Node::group(d.alloc_id(), instances);
        let before = symbols_read();
        leave_out_art(&mut group, &|n| matches!(n.kind, NodeKind::SymbolInstance { .. }), "?", &d.symbol_boxes());
        let (read, held) = (symbols_read() - before, d.symbols.len());
        assert!(read <= held, "{read} symbols read, {held} in the document");
        let names: Vec<Option<&str>> = group.children().into_iter().flatten().map(|n| n.name.as_deref()).collect();
        assert_eq!(names, vec![Some("Card"); COUNT]);
    }

    #[test]
    fn warp_node_maps_all_points_and_drops_live_shape() {
        let mut n = Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        warp_node_with(&mut n, &|p| Point::new(p.x * 2.0, p.y + 1.0), &Document::new(100.0, 100.0).symbol_boxes());
        let b = n.geometric_bounds().unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0.0, 1.0, 20.0, 11.0));
        if let NodeKind::Path { live, .. } = &n.kind {
            assert!(live.is_none());
        }
        let _ = PathData::default();
    }

    #[test]
    fn warp_pins_and_maps_gradients_once() {
        let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut n =
            Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(grad, Paint::None, 0.0));
        warp_node_with(&mut n, &|p| Point::new(p.x * 2.0, p.y + 1.0), &Document::new(100.0, 100.0).symbol_boxes());
        let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!() };
        let geom = g.geom.expect("pinned before the warp");
        assert!(geom.start.distance(Point::new(0.0, 6.0)) < 1e-9 && geom.end.distance(Point::new(20.0, 6.0)) < 1e-9, "{geom:?}");
    }

    /// A projection that is not finite, or whose denominator is zero everywhere, leaves the node as it is.
    #[test]
    fn an_unusable_projection_is_refused() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let node = Node::path(vectorcraft_doc::NodeId(1), square, Appearance::default_art());
        let with_last_row = |row| Homography([[1.0, 0.0, 5.0], [0.0, 1.0, 0.0], row]);
        for row in [[0.0, 0.0, 0.0], [0.0, 0.0, f64::NAN], [f64::INFINITY, 0.0, 1.0]] {
            let mut n = node.clone();
            assert!(!project_node(&mut n, &with_last_row(row)), "{row:?}");
            assert_eq!(n, node, "{row:?}");
            assert_eq!(affine_of(&with_last_row(row)), None, "{row:?}");
        }
        assert_eq!(affine_of(&with_last_row([0.0, 0.0, 1.0])), Some(Affine::translate((5.0, 0.0))));
    }

    #[test]
    fn a_projection_carries_a_gradient_placed_past_the_horizon_with_its_path() {
        // The horizon is at x = 100, and the map is (x, y) / (1 - x / 100).
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]);
        let mut paint = GradientPaint::new(Gradient::new(vectorcraft_color::GradientKind::Radial, vec![]));
        paint.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(150.0, 10.0), end: Point::new(160.0, 10.0), aspect: 1.0, focal: None });
        let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
        let mut n = Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 20.0)), look);
        assert!(project_node(&mut n, &h));
        let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient") };
        // At the center (50, 10) the map gives (100, 20), and x grows by 4 and y by 0.4 for each point
        // to the right.
        let start = g.geom.expect("placed").start;
        assert!(start.distance(Point::new(500.0, 60.0)) < 1e-9, "{start:?}");
    }

    /// The map of a box without a width or a height is measured only inside the box. The axis that the
    /// box has no size along keeps its scale and turns with the other one.
    #[test]
    fn a_flat_box_is_not_measured_outside_itself() {
        // A quarter turn that doubles lengths, on `on` only. Elsewhere the map gives a far place.
        let turn = Affine::new([0.0, 2.0, -2.0, 0.0, 30.0, 40.0]);
        let check = |on: Rect, x: (f64, f64), y: (f64, f64)| {
            let f = |p: Point| {
                let inside = p.x >= on.x0 && p.x <= on.x1 && p.y >= on.y0 && p.y <= on.y1;
                if inside { turn * p } else { Point::new(1e6, -1e6) }
            };
            let a = affine_in_box(&f, on);
            let c = on.center();
            assert!((a * c).distance(turn * c) < 1e-6, "{on:?}: {a:?}");
            let [xx, xy, yx, yy, _, _] = a.as_coeffs();
            let off = Vec2::new(xx, xy) - Vec2::from(x);
            assert!(off.hypot() < 1e-6 && (Vec2::new(yx, yy) - Vec2::from(y)).hypot() < 1e-6, "{on:?}: {a:?}");
        };
        check(Rect::new(10.0, 0.0, 10.0, 100.0), (0.0, 1.0), (-2.0, 0.0));
        check(Rect::new(0.0, 10.0, 100.0, 10.0), (0.0, 2.0), (-1.0, 0.0));
        check(Rect::new(10.0, 0.0, 10.0 + 1e-9, 100.0), (0.0, 1.0), (-2.0, 0.0));
        check(Rect::new(10.0, 10.0, 10.0, 10.0), (1.0, 0.0), (0.0, 1.0));
        check(Rect::new(0.0, 0.0, 10.0, 100.0), (0.0, 2.0), (-2.0, 0.0));
        // A map that draws the line together to a point gives no turn.
        let a = affine_in_box(&|_| Point::new(5.0, 6.0), Rect::new(10.0, 0.0, 10.0, 100.0));
        assert_eq!(a * Point::new(11.0, 50.0), Point::new(6.0, 6.0));
    }

    #[test]
    fn affine_near_recovers_affine_maps() {
        let a = Affine::new([2.0, 0.5, -0.3, 1.5, 10.0, -4.0]);
        let got = affine_near(&|p| a * p, Point::new(3.0, 7.0), 0.5);
        for (x, y) in a.as_coeffs().iter().zip(got.as_coeffs()) {
            assert!((x - y).abs() < 1e-9);
        }
    }

    /// A tall image and a tall path with a gradient, 10 pt in front of the horizon, follow the
    /// projection at their centers. 5% of their height is 50 pt, which reaches past the horizon.
    #[test]
    fn a_tall_object_beside_the_horizon_follows_the_projection_at_its_center() {
        // Points to the right of x = 100 are behind the viewer. At (80, 500) the page point is
        // (400, 2500), x grows by 25 and y by 125 for each point to the right, and y by 5 for each
        // point down.
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]);
        let near = |got: Point, want: (f64, f64)| assert!(got.distance(want.into()) < 1e-6, "{got:?}, not {want:?}");
        let image = vectorcraft_doc::ImageObject {
            key: "tall".into(),
            width: 20,
            height: 1000,
            xf: Affine::translate((70.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Image(Box::new(image)));
        assert!(project_node(&mut n, &h));
        let NodeKind::Image(image) = &n.kind else { panic!("an image") };
        near(image.xf * Point::new(0.0, 0.0), (150.0, -1250.0));
        near(image.xf * Point::new(20.0, 1000.0), (650.0, 6250.0));

        let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let tall = shapes::rectangle(Rect::new(70.0, 0.0, 90.0, 1000.0));
        let mut n = Node::path(vectorcraft_doc::NodeId(2), tall, Appearance::basic(grad, Paint::None, 0.0));
        assert!(project_node(&mut n, &h));
        let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient") };
        let geom = g.geom.expect("pinned before the projection");
        // The lines of one color stay upright on the page, so the gradient stays level: its end is
        // where the line that goes through (650, 3750), the place of its old end, crosses it.
        near(geom.start, (150.0, 1250.0));
        near(geom.end, (650.0, 1250.0));
    }

    /// A blend with a single key object left is measured by that object, so its stored spine does not
    /// keep it off a plane. The spine is projected with the key object while all of it is in front of
    /// the viewer, and is kept as it is otherwise.
    #[test]
    fn the_spine_of_a_blend_with_one_key_object_does_not_count() {
        // Points to the right of x = 100 are behind the viewer. (50, 20) goes to (100, 40), and
        // (80, 20) to (400, 100).
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]]);
        let d = vectorcraft_doc::Document::new(500.0, 500.0);
        let symbols = d.symbol_boxes();
        let line = |a: (f64, f64), b: (f64, f64)| PathData::single(craft_geom::SubPath::polyline(&[a.into(), b.into()], false));
        let start = (50.0, 20.0);
        for (what, end, projected) in [("in front", (80.0, 20.0), Some((400.0, 100.0))), ("behind", (150.0, 20.0), None)] {
            let key = shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0));
            let key = Node::path(vectorcraft_doc::NodeId(1), key, Appearance::default_art());
            let mut key_points = vec![];
            collect_points_with(&key, &symbols, &mut key_points);
            let key_box = key.geometric_bounds();
            let stored = line(start, end);
            let spec = BlendSpec { spine: Some(stored.clone()), key_anchors: vec![0, 1], ..Default::default() };
            let mut n = Node::new(vectorcraft_doc::NodeId(2), NodeKind::Blend { children: vec![Arc::new(key)], spec: Box::new(spec) });
            let mut points = vec![];
            collect_points_with(&n, &symbols, &mut points);
            assert_eq!(points, key_points, "{what}: the points of the key object alone");
            assert_eq!(bounds_in_perspective(&n, &symbols), key_box, "{what}: the box of the key object alone");

            assert!(project_node_with(&mut n, &h, Some(&symbols)));
            let NodeKind::Blend { spec, .. } = &n.kind else { panic!("a blend") };
            let want = projected.map_or(stored, |end| line((100.0, 40.0), end));
            let [got, want] = [spec.spine.as_ref().unwrap(), &want].map(|path| {
                let mut points = vec![];
                collect_path(path, &mut points);
                points
            });
            assert_eq!(got.len(), want.len(), "{what}");
            for (a, b) in got.iter().zip(&want) {
                assert!(a.distance(*b) < 1e-9, "{what}: {got:?}, not {want:?}");
            }
            assert_eq!(spec.key_anchors, vec![0, 1], "{what}: the anchors for later key objects");
        }
    }

    /// In a repeat, an instance projected partly behind the viewer is measured as the 20 pt square,
    /// hidden or shown, and the instance beside it by its art. An instance that a clip group in the
    /// repeat clips does not count. An envelope of the two is measured by its own shape in perspective, also
    /// where it draws the art past that shape, and [`bounds_where_drawn`] measures the art.
    #[test]
    fn a_repeat_counts_an_instance_behind_the_viewer_as_a_square_and_an_envelope_as_its_shape() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        // The art reaches 100 pt to each side of the 20 pt square that stands for the symbol.
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-100.0, -10.0, 100.0, 10.0)), Appearance::default_art());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Long".into(), art: Arc::new(art) });
        let mut instance = || Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Long".into(), xf: Affine::translate((50.0, 50.0)) });
        let shown = instance();
        let mut behind = instance();
        // Points to the right of x = 100 are behind the viewer.
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.01, 0.0, 1.0]);
        behind.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..Default::default() }));
        let id = d.alloc_id();
        let symbols = d.symbol_boxes();
        assert!(shown.projected_corners(&symbols).is_some() && behind.projected_corners(&symbols).is_none());
        for visible in [false, true] {
            let mut behind = behind.clone();
            behind.visible = visible;
            let points = [(40.0, 40.0), (60.0, 40.0), (40.0, 60.0), (60.0, 60.0)].map(Point::from).to_vec();
            let content = vec![Arc::new(shown.clone()), Arc::new(behind)];
            let radial = vectorcraft_doc::RepeatKind::Radial {
                instances: 3,
                radius: 50.0,
                center: Point::new(200.0, 200.0),
                reverse_overlap: false,
                start_angle: 0.0,
                end_angle: 360.0,
            };
            let repeat = |source| Node::new(id, NodeKind::Repeat(vectorcraft_doc::RepeatSpec { source, kind: radial.clone() }));
            let both = repeat(content.clone());
            assert_ne!(both.geometric_bounds_with(&symbols), both.geometric_bounds(), "the art is wider than the square");
            let NodeKind::SymbolInstance { xf, .. } = content[1].kind else { panic!("an instance") };
            let mut without_art = (*content[1]).clone();
            without_art.kind = NodeKind::SymbolInstance { symbol: "None".into(), xf };
            let beside_square = vec![content[0].clone(), Arc::new(without_art)];
            let want = repeat(beside_square.clone()).geometric_bounds_with(&symbols);
            assert_ne!(want, both.geometric_bounds(), "the other instance counts by its art");
            assert_eq!(bounds_in_perspective(&both, &symbols), want);
            // Clipped art does not count.
            let clip = Arc::new(Node::path(id, shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), Appearance::default_art()));
            let clipped = Node::new(id, NodeKind::Group { children: vec![clip, content[1].clone()], clip: true });
            let clipped = repeat(vec![content[0].clone(), Arc::new(clipped)]);
            assert_ne!(clipped.geometric_bounds_with(&symbols), clipped.geometric_bounds(), "the art is wider than the square");
            assert_eq!(bounds_in_perspective(&clipped, &symbols), clipped.geometric_bounds_with(&symbols));
            let envelope = NodeKind::Envelope {
                content,
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                fidelity: 50.0,
                editing: false,
                options: vectorcraft_doc::live::EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
            };
            let n = Node::new(id, envelope);
            let surface = Rect::new(40.0, 40.0, 60.0, 60.0);
            let drawn = n.visual_bounds_with(&symbols).unwrap();
            assert!(drawn.x0 < surface.x0 - 1.0 && drawn.x1 > surface.x1 + 1.0, "{drawn:?}: the art is drawn past the surface");
            assert_eq!(bounds_in_perspective(&n, &symbols), Some(surface));
            // Where it draws, the envelope has the art of the first instance and the square of the other.
            let mut squared = n.clone();
            *squared.children_mut().unwrap() = beside_square;
            let want = squared.drawn_geometric_bounds_with(&symbols);
            assert_ne!(want, Some(surface));
            assert_eq!(bounds_where_drawn(&n, &symbols), want);
        }
    }
}
