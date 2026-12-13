use std::collections::HashMap;

use super::align::choice;
use super::pixelgrid::{aligned_symbols, in_aligned_compound, keep_compound_aligned_at, refresh as refresh_pixel_aligned};
use super::spans::Spans;
use super::transform::{
    TRANSFORM_SWITCHES, about, apply_transform, check_origin, resize_type_area, scaling_options, transform_node, transforms_objects,
};
use super::{
    Affine, Document, EngineError, NodeId, OrientedBox, Point, Rect, Result, Scaling, Session, Value, bad, bool_or, check_numbers, check_switches,
    effects, f64_or, json, point_param, selected_roots_to_transform, snaps_after_edit,
};

pub(super) fn set_bounds(s: &mut Session, p: &Value) -> Result<Value> {
    match bounds_transform(s, p, selected_roots_to_transform(s)?, 0.0, true)? {
        Bounds::Anchors(ids, b) => set_anchor_bounds(s, p, ids, b),
        Bounds::Objects(ids, xf) => apply_transform(s, "Transform", ids, xf, p, false),
    }
}

/// What `object.setBounds` does with its values ([`bounds_transform`]).
enum Bounds {
    /// With anchors selected with Direct Selection: the objects and the box of the anchors that
    /// [`set_anchor_bounds`] moves or scales.
    Anchors(Vec<NodeId>, Rect),
    /// The objects and the transform that gives them the values.
    Objects(Vec<NodeId>, Affine),
}

/// A previewed `object.setBounds` that transforms objects runs as `object.transform` with the
/// transform [`bounds_transform`] finds for it, so the interaction commits that transform (Transform
/// Again repeats it, and the journal holds it). A bounding-box handle drag with Use Preview Bounds
/// previews `object.setBounds`. The objects are those `object.transform` transforms (a path of a
/// compound path selected on its own is one), and the art keeps at least 1e-4 of its width and
/// height, as with [`vectorcraft_tools::bbox::scale_for_drag`]. `None` with anchors selected with
/// Direct Selection and when the values are not valid.
pub(crate) fn bounds_rewrite(s: &Session, cmd: &str, params: &Value) -> Option<(String, Value)> {
    if cmd != "object.setBounds" {
        return None;
    }
    let Ok(Bounds::Objects(_, xf)) = bounds_transform(s, params, selected_roots_to_transform(s).ok()?, 1e-4, true) else { return None };
    let mut p = params.as_object().cloned().unwrap_or_default();
    for k in ["x", "y", "width", "height", "reference", "proportional", "basis", "origin"] {
        p.remove(k);
    }
    p.insert("matrix".into(), json!(xf.as_coeffs()));
    Some(("object.transform".to_string(), Value::Object(p)))
}

/// The transform that gives object `id` on its own the place and size `p` asks for, as
/// `object.setBounds` measures them (Use Preview Bounds, `strokes`, `reference`, `proportional`, `basis`),
/// whatever anchors are direct-selected. The art keeps at least 1e-4 of its width and height.
pub(crate) fn object_bounds_transform(s: &Session, p: &Value, id: NodeId) -> Result<Affine> {
    object_bounds_transform_keeping(s, p, id, 1e-4)
}

/// [`object_bounds_transform`] with the art keeping at least `least` of its width and height
/// (0: any scale the values ask for).
pub(crate) fn object_bounds_transform_keeping(s: &Session, p: &Value, id: NodeId, least: f64) -> Result<Affine> {
    match bounds_transform(s, p, vec![id], least, false)? {
        Bounds::Objects(_, xf) => Ok(xf),
        Bounds::Anchors(..) => Err(EngineError::Other("no bounds".into())),
    }
}

/// How `object.setBounds` with params `p` changes the objects `ids`. A scale that would leave the
/// art with a width or height below `least` of the one it has keeps `least` of it. With `anchors`,
/// direct-selected anchors are what changes ([`Bounds::Anchors`]).
///
/// Objects aligned to the pixel grid snap to it after the transform, each horizontal and vertical
/// edge to its nearest grid line, so a size that is not a whole number of points can come out up
/// to a point short or long. When the snapped size along a side given is more than half a point from the
/// size asked for, the objects are sized again for the whole size nearest it, and that transform is
/// kept when its snapped size is nearer.
fn bounds_transform(s: &Session, p: &Value, ids: Vec<NodeId>, least: f64, anchors: bool) -> Result<Bounds> {
    let first = bounds_transform_sized(s, p, ids, least, anchors, None)?;
    let Bounds::Objects(ids, xf) = &first else { return Ok(first) };
    // Only a width or height given is rounded, so a move needs no second measure.
    if !given(p, "width") && !given(p, "height") {
        return Ok(first);
    }
    let d = &s.doc()?.doc;
    let symbols = aligned_symbols(d);
    let paths = d.index_paths(ids.iter().copied());
    // A path of a pixel-aligned compound path snaps with the compound path ([`keep_compound_aligned_at`]).
    let snaps = |id: &NodeId| d.node(*id).is_some_and(|n| snaps_after_edit(n, &symbols)) || paths.get(id).is_some_and(|q| in_aligned_compound(d, q));
    if !transforms_objects(p) || !ids.iter().any(snaps) {
        return Ok(first);
    }
    let Some(frame) = basis_box(d, ids, s.bounds_measure(), page_basis(p)?) else { return Ok(first) };
    let (w, h) = wanted_size(p, frame.rect);
    let snapped = |xf: Affine| snapped_box(s, p, d, ids, &paths, xf, &frame);
    let Some(b) = snapped(*xf) else { return Ok(first) };
    // A side that the snap leaves within half a point of the size asked for is as near as whole sizes go.
    // A side not given is not rounded.
    let whole = |key: &str, size: f64, got: f64| {
        if given(p, key) && size > 0.0 && (got - size).abs() > 0.5 + 1e-9 { size.round().max(1.0) } else { size }
    };
    let mut size = [whole("width", w, b.width()), whole("height", h, b.height())];
    // With `proportional`, the side given leads ([`wanted_size`]): the other keeps its proportion to it,
    // and only that side counts toward how near a size is. A width and height given in the
    // proportion the objects have (Replace with Top Object's proportional fit, Sort Objects by area)
    // keep that proportion too, led by the side the snap leaves further off.
    let (fw, fh) = (frame.rect.width(), frame.rect.height());
    let in_proportion = given(p, "width") && given(p, "height") && (w * fh - h * fw).abs() <= 1e-6 * (w * fh).abs().max((h * fw).abs());
    let lead = if bool_or(p, "proportional", false) {
        if given(p, "width") && w > 0.0 {
            Some(0)
        } else if given(p, "height") && h > 0.0 {
            Some(1)
        } else {
            None
        }
    } else if in_proportion {
        Some(if (b.width() - w).abs() >= (b.height() - h).abs() { 0 } else { 1 })
    } else {
        None
    };
    // Only the sides given count toward how near a size is.
    let weight = |key: &str| if given(p, key) { 1.0 } else { 0.0 };
    let mut counts = [weight("width"), weight("height")];
    match lead {
        Some(0) if w > 0.0 => (size[1], counts) = (h * size[0] / w, [1.0, 0.0]),
        Some(1) if h > 0.0 => (size[0], counts) = (w * size[1] / h, [0.0, 1.0]),
        _ => {}
    }
    if size == [w, h] {
        return Ok(first);
    }
    let second = bounds_transform_sized(s, p, ids.clone(), least, anchors, Some(size))?;
    let miss = |b: Rect| counts[0] * (b.width() - w).abs() + counts[1] * (b.height() - h).abs();
    match &second {
        Bounds::Objects(_, again) if snapped(*again).is_some_and(|nearer| miss(nearer) < miss(b)) => Ok(second),
        _ => Ok(first),
    }
}

/// The box of objects `ids`, found at `paths` in `d`'s tree, as `object.setBounds` measures it,
/// square to `frame`, after `xf` and the snap to the pixel grid that follows it ([`transform_node`]),
/// the snap of a pixel-aligned compound path whose path is among them included
/// ([`keep_compound_aligned_at`]), and the snap of pixel-aligned symbols' instances. With `typeAreas`,
/// area type is measured with its frame reshaped, as [`apply_transform`] applies it ([`resize_type_area`]).
fn snapped_box(
    s: &Session,
    p: &Value,
    d: &Document,
    ids: &[NodeId],
    paths: &HashMap<NodeId, Vec<usize>>,
    xf: Affine,
    frame: &OrientedBox,
) -> Option<Rect> {
    let symbols = d.symbol_boxes();
    let to_local = frame.to_doc().inverse();
    let sc = if Scaling::factor(xf).is_some() { scaling_options(s, p) } else { Scaling::default() };
    let areas = bool_or(p, "typeAreas", false);
    let at: Vec<&[usize]> = ids.iter().filter_map(|id| paths.get(id)).map(Vec::as_slice).collect();
    let mut after = d.clone();
    for q in &at {
        if let Some(n) = after.node_mut_at(q)
            && !(areas && resize_type_area(n, xf))
        {
            transform_node(n, xf, sc, true);
        }
    }
    for q in &at {
        keep_compound_aligned_at(&mut after, q, sc);
    }
    // The pass that follows every edit ([`Session::edit`]): instances of pixel-aligned symbols that the
    // transform leaves at their symbol's natural size go to whole points.
    refresh_pixel_aligned(d, &mut after);
    at.iter()
        .filter_map(|q| after.node_at(q))
        .fold(None, |acc, n| craft_geom::union_opt(acc, effects::preview::bounds_in_with(&symbols, n, to_local, s.bounds_measure())))
}

/// [`bounds_transform`] for the width and height `size` in place of those `p` asks for.
fn bounds_transform_sized(s: &Session, p: &Value, ids: Vec<NodeId>, least: f64, anchors: bool, size: Option<[f64; 2]>) -> Result<Bounds> {
    check_numbers(p, &["x", "y", "width", "height", "reference"], "object.setBounds")?;
    let refi = reference_index(p)?;
    let st = s.doc()?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.setBounds")?;
    check_switches(p, &["proportional", "interpolate"], "object.setBounds")?;
    let page = page_basis(p)?;
    check_origin(p, "object.setBounds")?;
    let origin = point_param(p, "origin");
    if origin.is_some() && (given(p, "x") || given(p, "y")) {
        return Err(bad("object.setBounds", "origin cannot be given with x or y"));
    }
    let how = s.bounds_measure();
    if anchors
        && transforms_objects(p)
        && !bool_or(p, "copy", false)
        && let Some(b) = effects::preview::anchor_bounds_with(&st.selection, &st.doc, how)
    {
        if origin.is_some() {
            return Err(bad("object.setBounds", "origin cannot be given with anchor points selected"));
        }
        return Ok(Bounds::Anchors(ids, b));
    }
    let d = &s.doc()?.doc;
    // Sizes are measured square to the bounding box, which a rotation turns with the objects, or
    // square to the page with `basis` "page": the math below runs in that frame. With Measure Type by
    // Glyph Bounds, point type is measured by its glyphs' ink, which a transform of the type moves and
    // scales with it.
    let geometric = effects::preview::Measure { preview: false, ..how };
    let frame = basis_box(d, &ids, geometric, page).ok_or_else(|| EngineError::Other("no bounds".into()))?;
    let g = frame.rect;
    let symbols = d.symbol_boxes();
    let by_glyphs = how.glyphs && ids.iter().filter_map(|id| d.node(*id)).any(|n| effects::preview::by_glyphs(&symbols, n, how));
    // With Use Preview Bounds the values measure the visual box as drawn, whose margins around the
    // geometric box (left, top, right, bottom) scale with the strokes or stay. The margins of
    // `vs`, the visual box without the strokes in symbols' art, scale; those strokes keep their
    // weight when an instance scales, so the rest of the margins stay. Type measured by its glyphs
    // is measured as drawn after each scale tried instead (below).
    let (v, vs) = if s.prefs.use_preview_bounds {
        let v = basis_box(d, &ids, how, page).map_or(g, |b| b.rect);
        (v, if by_glyphs { v } else { scaling_box(d, &ids, &frame).unwrap_or(g) })
    } else {
        (g, g)
    };
    let margins = |b: Rect| [g.x0 - b.x0, g.y0 - b.y0, b.x1 - g.x1, b.y1 - g.y1];
    let (m, all) = (margins(vs), margins(v));
    let fixed = [all[0] - m[0], all[1] - m[1], all[2] - m[2], all[3] - m[3]];
    let rp = craft_geom::reference_point(v, refi);
    let (w, h) = size.map_or_else(|| wanted_size(p, v), |[w, h]| (w, h));
    // The geometric scale that gives the visual size: margins grow by the strokes' scale `f`. It is
    // exact for proportional scales of one path; [`Spans::refit`] checks it, and solves for the
    // scales where it misses.
    let strokes = bool_or(p, "strokes", s.prefs.scale_strokes);
    let ratio = |size: f64, geo: f64, margin: f64| if geo > 1e-9 { (size - margin) / geo } else { 1.0 };
    let f = |sx: f64, sy: f64| if strokes { (sx * sy).abs().sqrt() } else { 1.0 };
    // The strokes' scale `f0`: the size left after the margins in symbols' art, which stay, over
    // `vs`, whose margins scale.
    let (lx, ly) = (ratio(w - fixed[0] - fixed[2], vs.width(), 0.0), ratio(h - fixed[1] - fixed[3], vs.height(), 0.0));
    let f0 = f(if g.width() > 1e-9 { lx } else { 1.0 }, if g.height() > 1e-9 { ly } else { 1.0 });
    // When a size of 0 or more is smaller than the margins and some of them stay, the geometry
    // gets no width or height: the visual box is then as small as it can be. The margins in
    // symbols' art stay, and so does every margin when strokes do not scale.
    let fit = |size: f64, geo: f64, scaling: f64, kept: f64| {
        let s = ratio(size, geo, scaling * f0 + kept);
        let stays = if strokes { kept } else { scaling + kept };
        if s < 0.0 && size >= 0.0 && stays > 0.0 { 0.0 } else { s }
    };
    let sx = fit(w, g.width(), m[0] + m[2], fixed[0] + fixed[2]);
    let sy = fit(h, g.height(), m[1] + m[3], fixed[1] + fixed[3]);
    let scale = about(rp, Affine::scale_non_uniform(sx, sy));
    // Move the new visual box's reference point to x, y (default: where it was): the geometric
    // box's reference point moves with the art, the margin from it to `vs`'s by `f`, and the
    // margin from that one to the visual box's stays.
    let gp = craft_geom::reference_point(g, refi);
    let sp = craft_geom::reference_point(vs, refi);
    let new_rp = scale * gp + (sp - gp) * f(sx, sy) + (rp - sp);
    // x, y place the reference point on the page.
    let at = frame.to_doc() * rp;
    // When every value given is the current one, the transform is the identity. Computing it can
    // leave a rounding error in it on a rotated object or with Use Preview Bounds.
    let current = |k: &str, now: f64| p.get(k).and_then(Value::as_f64).is_none_or(|x| x == now);
    if current("x", at.x) && current("y", at.y) && current("width", v.width()) && current("height", v.height()) {
        return Ok(Bounds::Objects(ids, Affine::IDENTITY));
    }
    let to = frame.to_local(Point::new(f64_or(p, "x", at.x), f64_or(p, "y", at.y)));
    // The scales and the point above can miss the size or the reference point when the margins of
    // the objects differ, the members of groups and the objects in symbols' art included, and with
    // strokes that scale, when the sizes are out of proportion. The objects are then measured one
    // by one ([`Spans::measure`]), and the scales solved for. Objects with geometry effects,
    // objects with a stroke that stops at the corners of a segment at a slant (butt caps, bevel and
    // miter joins), whose margins change with the segment's direction, and type measured by its
    // glyphs, are measured as drawn after each scale tried instead ([`refit_drawn`]).
    let to_local = frame.to_doc().inverse();
    let drawn = || {
        by_glyphs
            || ids
                .iter()
                .filter_map(|id| d.node(*id))
                .any(|n| effects::preview::draws_geometry(&symbols, n) || n.has_slanted_stroke_corners(&symbols, to_local))
    };
    // Without Use Preview Bounds the box has no margins (`v`, `vs` and `g` are one box, glyph ink
    // included), so the scales above are exact and nothing is refitted.
    let options = scaling_options(s, p);
    // The box of the objects as drawn after a scale by `sx` and `sy` about the reference point.
    let measure = |sx: f64, sy: f64| {
        let xf = frame.conjugate(about(rp, Affine::scale_non_uniform(sx, sy)));
        let sc = if Scaling::factor(xf).is_some() { options } else { Scaling::default() };
        ids.iter().filter_map(|id| d.node(*id)).fold(None, |acc, n| {
            let mut n = n.clone();
            n.transform(xf, sc);
            craft_geom::union_opt(acc, effects::preview::bounds_in_with(&symbols, &n, to_local, how))
        })
    };
    let solved = if !(s.prefs.use_preview_bounds && w >= 0.0 && h >= 0.0) {
        None
    } else if transforms_objects(p) && !bool_or(p, "typeAreas", false) && drawn() {
        // The scales above keep the effects' reach as a margin that stays, and give 0 for a size
        // smaller than that reach. Strokes and effects that scale shrink the reach with the art, so
        // the search then starts from the size wanted over the size as drawn.
        let seed = |s: f64, size: f64, now: f64| if s <= 0.0 && size > 0.0 && now > 1e-9 { size / now } else { s };
        refit_drawn(measure, refi, [w, h], (seed(sx, w, v.width()), seed(sy, h, v.height())), [g.width() > 1e-9, g.height() > 1e-9], None)
    } else {
        Spans::measure(d, &ids, &frame, strokes).refit(rp, refi, [w, h], (sx, sy, new_rp))
    };
    let (sx, sy, new_rp) = solved.unwrap_or((sx, sy, new_rp));
    // In proportion along the page's axes, art turned by an angle that is not a multiple of 90° keeps its shape: one
    // scale gives the side given (the width when both are) its size, and the other side follows. With Use Preview
    // Bounds that scale is solved for against the objects as drawn, whose margins (strokes, effects) can scale with
    // them; without it the box has no margins and the ratio is exact.
    let (sx, sy, new_rp) = match page.then(|| uniform_page_scale(p, d, &ids, geometric)).flatten() {
        Some(by_width) if bool_or(p, "proportional", false) && g.width() > 1e-9 && g.height() > 1e-9 => {
            let k = if by_width {
                fit_uniform(w, g.width(), m[0] + m[2], fixed[0] + fixed[2], strokes)
            } else {
                fit_uniform(h, g.height(), m[1] + m[3], fixed[1] + fixed[3], strokes)
            };
            let closed = (k, k, about(rp, Affine::scale(k)) * gp + (sp - gp) * f(k, k) + (rp - sp));
            // As above, a negative size is not refitted: the closed form turns the art over.
            if s.prefs.use_preview_bounds && k >= 0.0 && transforms_objects(p) && !bool_or(p, "typeAreas", false) {
                let side = |b: Rect| if by_width { b.width() } else { b.height() };
                refit_uniform(|k| measure(k, k).map(side), if by_width { w } else { h }, k)
                    .and_then(|k| measure(k, k).map(|b| (k, k, craft_geom::reference_point(b, refi))))
                    .unwrap_or(closed)
            } else {
                closed
            }
        }
        _ => (sx, sy, new_rp),
    };
    // A scale below `least` of art with a width (height) keeps `least`, and the reference point
    // moves with the scales as above.
    let keep = |s: f64, geo: f64| if geo > 1e-9 && (0.0..least).contains(&s) { least } else { s };
    let (kx, ky) = (keep(sx, g.width()), keep(sy, g.height()));
    let scale = about(rp, Affine::scale_non_uniform(kx, ky));
    let new_rp = if (kx, ky) == (sx, sy) { new_rp } else { scale * gp + (sp - gp) * f(kx, ky) + (rp - sp) };
    let xf = frame.conjugate(Affine::translate(to - new_rp) * scale);
    // `origin` stays where it is instead of the reference point.
    let xf = origin.map_or(xf, |o| Affine::translate(o - xf * o) * xf);
    Ok(Bounds::Objects(ids, xf))
}

/// The scales along x and y that give the box `measure` returns for them the size `size`, and point
/// `refi` of that box: the point that goes to the reference point's place. The search starts at
/// `start`. Each step measures how the width and the height change with each scale that `free`
/// marks true, by measuring again with that scale moved by 1e-4 of it (at least 1e-6), and moves
/// those scales by the least-squares solution of that linear change, never below 0. The width can
/// change with the y scale and the height with the x scale (a geometry effect can turn the art). A
/// scale that `free` marks false stays as it is. The search stops when both sizes are within 1e-9
/// of the sizes wanted (of the largest of 1 and those sizes), when no scale moves, when `measure`
/// finds no box, or after 16 steps. It returns the scales whose box met both stopping tolerances,
/// and otherwise the scales whose box came nearest. `None` when `measure`
/// finds no box for `start`. Each stopping tolerance in `tolerances`, when given, is capped at
/// the default tolerance.
pub(crate) fn refit_drawn(
    measure: impl Fn(f64, f64) -> Option<Rect>,
    refi: usize,
    size: [f64; 2],
    start: (f64, f64),
    free: [bool; 2],
    tolerances: Option<[f64; 2]>,
) -> Option<(f64, f64, Point)> {
    let [w, h] = size;
    let tolerance = 1e-9 * w.max(h).max(1.0);
    let tolerances = tolerances.unwrap_or([tolerance; 2]).map(|t| t.min(tolerance));
    let miss = |b: Rect| (b.width() - w).abs() + (b.height() - h).abs();
    let met = |b: Rect| (b.width() - w).abs() <= tolerances[0] && (b.height() - h).abs() <= tolerances[1];
    let (mut sx, mut sy) = start;
    let mut b = measure(sx, sy)?;
    let mut best = (sx, sy, b);
    for _ in 0..16 {
        if met(b) {
            break;
        }
        let f = [b.width() - w, b.height() - h];
        // How the width and the height change with the x scale (`a`) and the y scale (`c`).
        let change = |x: bool| -> Option<[f64; 2]> {
            let (on, s) = if x { (free[0], sx) } else { (free[1], sy) };
            if !on {
                return Some([0.0, 0.0]);
            }
            let ds = (s.abs() * 1e-4).max(1e-6);
            let m = if x { measure(sx + ds, sy) } else { measure(sx, sy + ds) }?;
            Some([(m.width() - b.width()) / ds, (m.height() - b.height()) / ds])
        };
        let (Some(a), Some(c)) = (change(true), change(false)) else { break };
        let dot = |u: [f64; 2], v: [f64; 2]| u[0] * v[0] + u[1] * v[1];
        let (aa, ac, cc, af, cf) = (dot(a, a), dot(a, c), dot(c, c), dot(a, f), dot(c, f));
        let det = aa * cc - ac * ac;
        let (dx, dy) = if det > 1e-12 * aa * cc && det > 0.0 {
            ((ac * cf - cc * af) / det, (ac * af - aa * cf) / det)
        } else if aa >= cc && aa > 0.0 {
            (-af / aa, 0.0)
        } else if cc > 0.0 {
            (0.0, -cf / cc)
        } else {
            break;
        };
        let (nx, ny) = ((sx + dx).max(0.0), (sy + dy).max(0.0));
        if !(nx.is_finite() && ny.is_finite()) || (nx == sx && ny == sy) {
            break;
        }
        let Some(next) = measure(nx, ny) else { break };
        (sx, sy, b) = (nx, ny, next);
        // A box that meets both tolerances wins over a nearer sum that misses one of them.
        if met(b) || miss(b) < miss(best.2) {
            best = (sx, sy, b);
        }
    }
    let (sx, sy, b) = best;
    Some((sx, sy, craft_geom::reference_point(b, refi)))
}

/// The `width` and `height` `object.setBounds` asks for a box now `b`: the one not given stays, or
/// with `proportional` follows the one given.
fn wanted_size(p: &Value, b: Rect) -> (f64, f64) {
    let mut w = f64_or(p, "width", b.width());
    let mut h = f64_or(p, "height", b.height());
    if bool_or(p, "proportional", false) {
        if given(p, "width") && b.width() > 0.0 {
            h = b.height() * w / b.width();
        } else if given(p, "height") && b.height() > 0.0 {
            w = b.width() * h / b.height();
        }
    }
    (w, h)
}

/// Whether `object.setBounds` params `p` give a number for `key`. A missing key and null are omitted.
fn given(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_f64).is_some()
}

/// `object.setBounds` with anchors selected with Direct Selection (#1824): the values are those of
/// `b`, the box around the anchors (and the objects selected whole) square to the page, and only
/// the anchors, their handles with them, and those objects move or scale.
fn set_anchor_bounds(s: &mut Session, p: &Value, ids: Vec<NodeId>, b: Rect) -> Result<Value> {
    let refi = reference_index(p)?;
    let rp = craft_geom::reference_point(b, refi);
    let (w, h) = wanted_size(p, b);
    // A single anchor, or anchors in a line, have no size to scale on that side.
    let ratio = |size: f64, now: f64| if now > 1e-9 { size / now } else { 1.0 };
    let scale = about(rp, Affine::scale_non_uniform(ratio(w, b.width()), ratio(h, b.height())));
    let to = Point::new(f64_or(p, "x", rp.x), f64_or(p, "y", rp.y));
    apply_transform(s, "Transform", ids, Affine::translate(to - rp) * scale, p, true)
}

/// Whether `object.setBounds` params `p` measure the box square to the page (`basis` "page") instead of
/// the bounding box, rotated with rotated objects ("box", the default).
fn page_basis(p: &Value) -> Result<bool> {
    Ok(choice(p, "object.setBounds", "basis", &["box", "page"])? == Some("page"))
}

/// The box of objects `ids` in `d` measured by `how`: square to the page with `page`, else square to
/// the objects' own shared angle.
fn basis_box(d: &Document, ids: &[NodeId], how: effects::preview::Measure, page: bool) -> Option<OrientedBox> {
    if page { effects::preview::bounds_of_with(d, ids, how).map(OrientedBox::aligned) } else { effects::preview::oriented_bounds_with(d, ids, how) }
}

/// For `basis` "page": `Some(true)` when one scale sizes objects `ids` by the width `p` gives, `Some(false)` when by
/// its height, because their bounding box stands at an angle that is not a multiple of 90°, which a scale out of
/// proportion along the page's axes would slant; `None` when their box is square to the page or no side is given.
fn uniform_page_scale(p: &Value, d: &Document, ids: &[NodeId], how: effects::preview::Measure) -> Option<bool> {
    let angle = effects::preview::oriented_bounds_with(d, ids, how)?.angle.rem_euclid(90.0);
    if angle.min(90.0 - angle) <= 1e-6 {
        return None;
    }
    if given(p, "width") { Some(true) } else { given(p, "height").then_some(false) }
}

/// The one scale that gives a side whose geometry is `geo` long the visual length `size`: `scaling` is the side's
/// margins that scale with the strokes when `strokes` is on (and stay otherwise), `kept` the margins that stay. A
/// size of 0 or more that is smaller than the margins that stay gives 0; a negative size gives a negative scale, which
/// turns the art over. A side with no length to scale gives 1, as the box basis's scales do.
fn fit_uniform(size: f64, geo: f64, scaling: f64, kept: f64, strokes: bool) -> f64 {
    let (span, stays) = if strokes { (geo + scaling, kept) } else { (geo, scaling + kept) };
    if span <= 1e-9 {
        return 1.0;
    }
    let k = (size - stays) / span;
    if k < 0.0 && size >= 0.0 { 0.0 } else { k }
}

/// The scale `k`, at least 0, for which `side(k)` is `size`, searched from `start`: each step measures how the side
/// changes with `k` (moved by 1e-4 of it, at least 1e-6) and moves `k` along that line. It stops when the side is
/// within 1e-9 of `size` (of the larger of 1 and `size`), after 16 steps, or when `side` finds no box, and returns the
/// scale whose side came nearest; `None` when `side` finds no box for `start`.
fn refit_uniform(side: impl Fn(f64) -> Option<f64>, size: f64, start: f64) -> Option<f64> {
    let tolerance = 1e-9 * size.max(1.0);
    let mut k = start.max(0.0);
    let mut got = side(k)?;
    let mut best = (k, (got - size).abs());
    for _ in 0..16 {
        if best.1 <= tolerance {
            break;
        }
        let dk = (k * 1e-4).max(1e-6);
        let Some(slope) = side(k + dk).map(|b| (b - got) / dk) else { break };
        if slope.abs() < 1e-12 {
            break;
        }
        k = (k - (got - size) / slope).max(0.0);
        let Some(next) = side(k) else { break };
        got = next;
        if (got - size).abs() < best.1 {
            best = (k, (got - size).abs());
        }
    }
    Some(best.0)
}

fn reference_index(p: &Value) -> Result<usize> {
    let reference = crate::cmd::number_or(p, "reference", 4.0, "object.setBounds")?;
    if !reference.is_finite() || reference < 0.0 || reference.fract() != 0.0 {
        return Err(crate::cmd::bad("object.setBounds", "`reference` must be a whole number"));
    }
    Ok(reference.min(8.0) as usize)
}

/// The visual box of `ids` square to `frame`, as [`Document::oriented_bounds`] measures it, with
/// symbol instances measured without the strokes in their art
/// ([`vectorcraft_doc::SymbolBoxes::without_art_strokes`]).
fn scaling_box(d: &Document, ids: &[NodeId], frame: &OrientedBox) -> Option<Rect> {
    let symbols = d.symbol_boxes().without_art_strokes();
    let to_local = frame.to_doc().inverse();
    ids.iter().filter_map(|id| d.node(*id)).fold(None, |acc, n| {
        let b = if frame.angle == 0.0 { n.visual_bounds_with(&symbols) } else { n.bounds_in(&symbols, to_local, true) };
        craft_geom::union_opt(acc, b)
    })
}

#[cfg(test)]
mod tests {
    use super::{Rect, fit_uniform, refit_drawn, refit_uniform};

    #[test]
    fn refit_uniform_reaches_the_size_of_a_side_that_does_not_scale_in_proportion() {
        // A side whose length grows with the square of the scale: 90 needs a scale of 3.
        let Some(k) = refit_uniform(|k| Some(10.0 * k * k), 90.0, 1.0) else { panic!("no box") };
        assert!((k - 3.0).abs() < 1e-9, "{k}");
        // No box for the start scale gives None.
        assert_eq!(refit_uniform(|_| None, 50.0, 1.0), None);
    }

    #[test]
    fn fit_uniform_clamps_a_small_size_and_keeps_a_negative_one() {
        // 100 long with 10 of margins that stay: 50 needs a scale of 0.4, 5 gives 0, -50 gives -0.6.
        assert!((fit_uniform(50.0, 100.0, 10.0, 0.0, false) - 0.4).abs() < 1e-12);
        assert_eq!(fit_uniform(5.0, 100.0, 10.0, 0.0, false), 0.0);
        assert!((fit_uniform(-50.0, 100.0, 10.0, 0.0, false) + 0.6).abs() < 1e-12);
        // With strokes that scale, the margins scale with the side: 55 over 110 is 0.5.
        assert!((fit_uniform(55.0, 100.0, 10.0, 0.0, true) - 0.5).abs() < 1e-12);
        assert_eq!(fit_uniform(50.0, 0.0, 0.0, 0.0, false), 1.0);
    }

    #[test]
    fn refit_drawn_prefers_the_box_that_meets_both_tolerances() {
        // The start box is 2e-6 too wide (outside the 1e-9 width tolerance). The step lands on the
        // right width with the height 3e-6 too tall (inside the 1e-4 height tolerance), a larger
        // summed miss than the start's.
        let measure = |sx: f64, _sy: f64| {
            let width = 0.05 * sx + 2e-6;
            let height = if sx < 1.0 { 100_000.000_003 } else { 100_000.0 };
            Some(Rect::new(0.0, 0.0, width, height))
        };
        let tolerances = [1e-9, 1e-4];
        let Some((sx, _, _)) = refit_drawn(measure, 0, [0.05, 100_000.0], (1.0, 1.0), [true, false], Some(tolerances)) else {
            panic!("refit_drawn found no box");
        };
        assert!(sx < 1.0, "the start scale came back: {sx}");
        let Some(b) = measure(sx, 1.0) else { panic!("no box") };
        assert!((b.width() - 0.05).abs() <= tolerances[0], "width {}", b.width());
        assert!((b.height() - 100_000.0).abs() <= tolerances[1], "height {}", b.height());
    }
}
