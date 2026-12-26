//! 3D Box and customizable shapes (`addon.shapes.*`), a built-in add-on: creates rotatable 3D boxes
//! (`addon.shapes.box3d`) and customizable rectangles, ellipses, polygons, stars and spirals
//! (`addon.shapes.rectangle`, `addon.shapes.ellipse`, `addon.shapes.polygon`, `addon.shapes.star`,
//! `addon.shapes.spiral`), and configures extended live-shape parameters on selected shapes
//! (`addon.shapes.configure`: symmetric or per-corner radii, pie/chord/arc/whole modes, polygon/star
//! spoke ratio, corner rounding, randomization, spiral turns/divergence/inner radius, and 3D box
//! rotation angles).

#[cfg(test)]
mod tests;

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeId, NodeKind};
use vectorcraft_tools::addons::box3d::CustomShape;

use super::super::create::insert_look;
use super::super::{CommandSpec, Result, Session, bool_or, check_numbers, check_switches, cmd, f64_or, f64_req, has_doc, has_selection, targets};

use vectorcraft_addons::shapes::{
    DIVERGENCE, INNER_RADIUS, ROUNDING, SPOKE_RATIO, TURNS, apply_shape_params, arc_mode, check_configure, count, not_negative, radii_param, ranged,
    rect_radii, size_or,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.shapes.rectangle",
            "Rectangle",
            [],
            None,
            "{x, y, width, height: pt (0 or more), radius?: pt (0 or more), radii?: [tl,tr,br,bl] (each 0 or more), startAngle?, endAngle?: degrees (the part of the outline kept, clockwise from its first anchor, the top-left corner; each side an equal share of 360; default 0 and 360), arcMode?: whole|pie|chord|arc, rotation?: deg clockwise about the centre (0: upright)} → {id}",
            has_doc,
            rectangle
        ),
        cmd!(
            "addon.shapes.ellipse",
            "Ellipse",
            [],
            None,
            "{x, y, width, height: pt (0 or more), startAngle?, endAngle?: degrees (counter-clockwise from 3 o'clock, as object.setLiveShape's pieStart and pieEnd; default 0 and 360), arcMode?: whole|pie|chord|arc, rotation?: deg clockwise about the centre (0: upright)} → {id}",
            has_doc,
            ellipse
        ),
        cmd!(
            "addon.shapes.polygon",
            "Polygon",
            [],
            None,
            "{cx, cy, radius: pt (0 or more), sides=6: a whole number 3 to 1000, rounded=0, randomized=0: -10 to 10, startAngle?, endAngle?: degrees (the part of the outline kept, clockwise from its first anchor, the top corner; each side an equal share of 360; default 0 and 360), arcMode?: whole|pie|chord|arc, rotation?: deg clockwise (0: a corner straight up)} → {id}",
            has_doc,
            polygon
        ),
        cmd!(
            "addon.shapes.star",
            "Star",
            [],
            None,
            "{cx, cy, radius1: pt (0 or more), radius2?: pt (0.01 to 1 times radius1; default half of it), points=5: a whole number 3 to 1000, rounded=0, randomized=0: -10 to 10, startAngle?, endAngle?: degrees (the part of the outline kept, clockwise from its first anchor, the top point; each side an equal share of 360; default 0 and 360), arcMode?: whole|pie|chord|arc, rotation?: deg clockwise (0: a point straight up)} → {id}",
            has_doc,
            star
        ),
        cmd!(
            "addon.shapes.spiral",
            "Spiral",
            [],
            None,
            "{cx, cy, radius: pt (0 or more), turns=3: 0.01 to 1024, divergence=1: 0 to 1000, innerRadius=0: 0 to 0.999 of radius, clockwise=true} → {id}",
            has_doc,
            spiral
        ),
        cmd!(
            "addon.shapes.box3d",
            "3D Box",
            [],
            None,
            "{x, y, width, height: pt (0 or more), angleX=30 (degrees about the level axis: positive tips the top away from you), angleY=30 (degrees about the upright axis: positive turns the right side away from you), angleZ=0 (degrees clockwise in the page), parallelX=false, parallelY=true, parallelZ=false} → {id}",
            has_doc,
            box3d
        ),
        cmd!(
            "addon.shapes.configure",
            "Configure Shape",
            [],
            None,
            "{ids?, radius?: pt in the document (0 or more; a larger one is fitted to what leaves the neighboring corners as much room: half the rectangle's shorter side at a right angle; a corner keeps a radius it already has), corners?: [0 to 3…] (the corners radius sets, tl 0, tr 1, br 2, bl 3; all four when left out; not with radii; the others keep theirs, or become square with reset), radii?: [tl,tr,br,bl] (each as radius), startAngle?, endAngle?: degrees (as addon.shapes.rectangle, ellipse, polygon and star take them: an ellipse's counter-clockwise from 3 o'clock, the others' clockwise along the outline), arcMode?: whole|pie|chord|arc, sides?: a whole number 3 to 1000, isStar? (a star made a polygon keeps its ratio, and true without spokeRatio gives it back), spokeRatio?: 0.01 to 1 (applied after isStar, and makes a polygon a star), rounded?, randomized?: -10 to 10, turns?: 0.01 to 1024, divergence?: 0 to 1000, innerRadius?: 0 to 0.999, angleX?, angleY?: degrees (as addon.shapes.box3d: positive tips the top, or turns the right side, away from you), angleZ?: degrees clockwise in the page, parallelX?, parallelY?, parallelZ?, reset?: bool (keeps sides, points, an ellipse's anchor count and a star's ratio)} an omitted value keeps each shape's setting; a shape that was moved, turned, scaled, skewed or mirrored is drawn where it is now (one drawn as a single straight line only when it was moved), and one whose anchors or handles were edited is a plain path that stays as it is; a change to a shape's anchor layout drops its key anchor, selected anchors and segments → {updated}",
            has_selection,
            configure
        ),
    ]
}

/// The size `p` gives for `key`: a number that is not negative.
fn size(p: &Value, key: &str, cmd: &str) -> Result<f64> {
    not_negative(f64_req(p, key, cmd)?, key, cmd)
}

fn parse_arc_params(p: &Value, cmd: &str) -> Result<((f64, f64), shapes::EllipseMode)> {
    let start = f64_or(p, "startAngle", 0.0);
    let end = f64_or(p, "endAngle", 360.0);
    let mode = arc_mode(p, cmd)?.unwrap_or(shapes::EllipseMode::Whole);
    let span = (end - start).rem_euclid(360.0);
    let pie = if mode == shapes::EllipseMode::Whole && (span < 1e-6 || (span - 360.0).abs() < 1e-6) { (0.0, 360.0) } else { (start, end) };
    Ok((pie, mode))
}

fn rect_of(p: &Value, c: &str) -> Result<Rect> {
    let x = f64_req(p, "x", c)?;
    let y = f64_req(p, "y", c)?;
    let w = size(p, "width", c)?;
    let h = size(p, "height", c)?;
    Ok(Rect::new(x, y, x + w, y + h))
}

fn rect_xf(r: Rect, rot: f64) -> Affine {
    if rot == 0.0 || !rot.is_finite() {
        Affine::translate(r.origin().to_vec2())
    } else {
        Affine::translate(r.center().to_vec2()) * craft_geom::rotate_deg(rot) * Affine::translate((-r.width() / 2.0, -r.height() / 2.0))
    }
}

fn insert_custom(s: &mut Session, label: &str, live: Option<LiveShape>, cs: CustomShape) -> Result<Value> {
    let path = match (&live, cs.needs_extra_storage()) {
        (Some(l), false) => l.to_path(),
        _ => cs.to_path(),
    };
    let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: live.map(Box::new), clipping: false, guide: false };
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let val = insert_look(s, label, kind, look, None, true)?;
    if cs.needs_extra_storage()
        && let Some(raw_id) = val.get("id").and_then(Value::as_u64)
        && let Ok(st) = s.doc_mut()
        && let Some(n) = std::sync::Arc::make_mut(&mut st.doc).node_mut(NodeId(raw_id))
    {
        cs.write_to_node(n);
        // A shape drawn pixel-aligned (Align New Objects to Pixel Grid) snaps its stored outline.
        super::super::object::snap_if_aligned(n);
    }
    Ok(val)
}

fn rectangle(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.rectangle";
    check_numbers(p, &["radius", "startAngle", "endAngle", "rotation"], c)?;
    let r = rect_of(p, c)?;
    let radius = size_or(p, "radius", 0.0, c)?;
    let radii = radii_param(p, c)?.unwrap_or([radius; 4]);
    let (pie, arc_mode) = parse_arc_params(p, c)?;
    let xf = rect_xf(r, f64_or(p, "rotation", 0.0));
    let live = LiveShape::Rectangle { w: r.width(), h: r.height(), radii, kinds: Default::default(), radii_relative: false, xf };
    let cs = CustomShape::Rectangle { w: r.width(), h: r.height(), radii, kinds: Default::default(), radii_relative: false, xf, pie, arc_mode };
    let label = if radii.iter().any(|&v| v > 0.0) { "Rounded Rectangle" } else { "Rectangle" };
    insert_custom(s, label, Some(live), cs)
}

fn ellipse(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.ellipse";
    check_numbers(p, &["startAngle", "endAngle", "rotation"], c)?;
    let r = rect_of(p, c)?;
    let (pie, arc_mode) = parse_arc_params(p, c)?;
    let xf = rect_xf(r, f64_or(p, "rotation", 0.0));
    let live = LiveShape::Ellipse { w: r.width(), h: r.height(), pie, xf, anchors: 4 };
    let cs = CustomShape::Ellipse { w: r.width(), h: r.height(), pie, arc_mode, xf, anchors: 4 };
    insert_custom(s, "Ellipse", Some(live), cs)
}

fn polygon(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.polygon";
    let center = Point::new(f64_req(p, "cx", c)?, f64_req(p, "cy", c)?);
    let r = size(p, "radius", c)?;
    check_numbers(p, &["sides", "rotation", "rounded", "randomized", "startAngle", "endAngle"], c)?;
    let sides = count(p, "sides", 6, c)?;
    let rot = f64_or(p, "rotation", 0.0);
    let rounded = ranged(p, "rounded", 0.0, &ROUNDING, c)?;
    let randomized = ranged(p, "randomized", 0.0, &ROUNDING, c)?;
    let (pie, arc_mode) = parse_arc_params(p, c)?;
    let xf = Affine::translate(center.to_vec2()) * craft_geom::rotate_deg(rot);
    let live = LiveShape::Polygon { radius: r, sides, xf, radii: vec![], kinds: vec![], radii_relative: false };
    let cs = CustomShape::Polygon {
        radius: r,
        sides,
        xf,
        radii: vec![],
        kinds: vec![],
        radii_relative: false,
        spoke_ratio: None,
        star_ratio: None,
        rounded,
        randomized,
        pie,
        arc_mode,
    };
    insert_custom(s, "Polygon", Some(live), cs)
}

fn star(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.star";
    let center = Point::new(f64_req(p, "cx", c)?, f64_req(p, "cy", c)?);
    let r1 = size(p, "radius1", c)?;
    check_numbers(p, &["radius2", "points", "rotation", "rounded", "randomized", "startAngle", "endAngle"], c)?;
    // The inner radius is a fraction of the outer one, in `SPOKE_RATIO`.
    let r2 = ranged(p, "radius2", r1 / 2.0, &(r1 * SPOKE_RATIO.start()..=r1 * SPOKE_RATIO.end()), c)?;
    let points = count(p, "points", 5, c)?;
    let rot = f64_or(p, "rotation", 0.0);
    let rounded = ranged(p, "rounded", 0.0, &ROUNDING, c)?;
    let randomized = ranged(p, "randomized", 0.0, &ROUNDING, c)?;
    let (pie, arc_mode) = parse_arc_params(p, c)?;
    let xf = Affine::translate(center.to_vec2()) * craft_geom::rotate_deg(rot);
    let ratio = if r1 > 1e-9 { (r2 / r1).clamp(*SPOKE_RATIO.start(), *SPOKE_RATIO.end()) } else { 0.5 };
    let cs = CustomShape::Polygon {
        radius: r1,
        sides: points,
        xf,
        radii: vec![],
        kinds: vec![],
        radii_relative: false,
        spoke_ratio: Some(ratio),
        star_ratio: None,
        rounded,
        randomized,
        pie,
        arc_mode,
    };
    insert_custom(s, "Star", cs.to_live_shape(), cs)
}

fn spiral(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.spiral";
    let center = Point::new(f64_req(p, "cx", c)?, f64_req(p, "cy", c)?);
    let r = size(p, "radius", c)?;
    check_numbers(p, &["turns", "divergence", "innerRadius"], c)?;
    check_switches(p, &["clockwise"], c)?;
    let turns = ranged(p, "turns", 3.0, &TURNS, c)?;
    let divergence = ranged(p, "divergence", 1.0, &DIVERGENCE, c)?;
    let inner_radius = ranged(p, "innerRadius", 0.0, &INNER_RADIUS, c)?;
    let clockwise = bool_or(p, "clockwise", true);
    let cs = CustomShape::Spiral { center, radius: r, turns, divergence, inner_radius, clockwise, xf: Affine::IDENTITY };
    insert_custom(s, "Spiral", None, cs)
}

fn box3d(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.box3d";
    let r = rect_of(p, c)?;
    check_numbers(p, &["angleX", "angleY", "angleZ"], c)?;
    check_switches(p, &["parallelX", "parallelY", "parallelZ"], c)?;
    let angle_x = f64_or(p, "angleX", 30.0);
    let angle_y = f64_or(p, "angleY", 30.0);
    let angle_z = f64_or(p, "angleZ", 0.0);
    let parallel_x = bool_or(p, "parallelX", false);
    let parallel_y = bool_or(p, "parallelY", true);
    let parallel_z = bool_or(p, "parallelZ", false);
    let cs = CustomShape::Box3d {
        w: r.width(),
        h: r.height(),
        angle_x,
        angle_y,
        angle_z,
        parallel_x,
        parallel_y,
        parallel_z,
        xf: Affine::translate(r.origin().to_vec2()),
    };
    let kind = NodeKind::Path { path: cs.to_path(), rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let val = insert_look(s, "3D Box", kind, look, Some("3D Box".into()), true)?;
    if let Some(raw_id) = val.get("id").and_then(Value::as_u64)
        && let Ok(st) = s.doc_mut()
        && let Some(n) = std::sync::Arc::make_mut(&mut st.doc).node_mut(NodeId(raw_id))
    {
        cs.write_to_node(n);
        super::super::object::snap_if_aligned(n);
    }
    Ok(val)
}

fn configure(s: &mut Session, p: &Value) -> Result<Value> {
    let c = "addon.shapes.configure";
    check_numbers(
        p,
        &[
            "radius",
            "startAngle",
            "endAngle",
            "sides",
            "spokeRatio",
            "rounded",
            "randomized",
            "turns",
            "divergence",
            "innerRadius",
            "angleX",
            "angleY",
            "angleZ",
        ],
        c,
    )?;
    check_switches(p, &["isStar", "parallelX", "parallelY", "parallelZ", "reset"], c)?;
    check_configure(p, c)?;
    let ids = targets(s, p)?;
    let reset = bool_or(p, "reset", false);
    let spiral_hint = p.get("turns").is_some() || p.get("divergence").is_some() || p.get("innerRadius").is_some();
    // The shapes the params change, worked out first so that a call that changes nothing records
    // no undo step.
    let changes: Vec<(NodeId, CustomShape, bool)> = {
        let doc = &s.doc()?.doc;
        ids.into_iter()
            .filter_map(|id| {
                let n = doc.node(id)?;
                let before = CustomShape::read_for_update(n, spiral_hint)?;
                let mut cs = before.clone();
                let stored = CustomShape::read(n).is_some();
                // Radii cut stretched corners again, also at the radii the rectangle has.
                let recut = rect_radii(p).is_some() && has_stretched_corners(n, &before);
                let changed = apply_shape_params(&mut cs, p, reset) && (cs != before || !stored || recut);
                changed.then(|| {
                    let relaid = relaid(n, &before, &cs);
                    (id, cs, relaid)
                })
            })
            .collect()
    };
    if changes.is_empty() {
        return Ok(json!({ "updated": 0 }));
    }
    let updated = s.edit("Live Shape", |d, sel| {
        let mut count = 0usize;
        for (id, cs, relaid) in &changes {
            let Some(n) = d.node_mut(*id) else { continue };
            cs.write_to_node(n);
            // Anchors and segments selected on the old layout would name others on a new one, or none.
            if *relaid {
                sel.select_path_whole(*id);
            }
            count += 1;
        }
        Ok(count)
    })?;
    Ok(json!({ "updated": updated }))
}

/// Whether `n`, read as the rectangle `shape`, has corners that setting its radii cuts again: those
/// of an older file, or of a rectangle cut to an arc (which has no live shape) that a transform
/// stretched.
fn has_stretched_corners(n: &vectorcraft_doc::Node, shape: &CustomShape) -> bool {
    match n.live_shape() {
        Some(live) => n.path_data().is_some_and(|path| super::super::object::needs_recut(path, live)),
        None => shape.has_stretched_corners(n),
    }
}

/// Whether an edit changes the anchor layout. Equal outlines keep it. Otherwise, only stored
/// shapes whose current anchors match the stored outline in order, within a size-relative 1e-6,
/// and with matching new anchor counts keep it: rectangles with the same drawn corner cuts and
/// effective arc cut; polygons with the same side count, star status, corner-cut mode, source-corner layout and effective arc cut;
/// ellipses with the same mode and effective pie angles (dormant on whole ellipses);
/// spirals with the same turns and direction.
fn relaid(n: &vectorcraft_doc::Node, old: &CustomShape, new: &CustomShape) -> bool {
    let Some(old_path) = n.path_data() else { return true };
    let new_path = new.to_path();
    if *old_path == new_path {
        return false;
    }
    if n.live_shape().is_none()
        && !n.extras().attrs.as_deref().is_some_and(|a| a.data.iter().any(|(k, _)| k == vectorcraft_tools::addons::box3d::KEY))
    {
        return true;
    }
    let counts = |path: &craft_geom::PathData| path.subpaths.iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>();
    let stored_path = old.to_path();
    let tolerance = stored_path.bounds().map_or(0.0, |b| b.width().hypot(b.height()) * 1e-6);
    if counts(old_path) != counts(&stored_path)
        || !old_path.anchors().zip(stored_path.anchors()).all(|((_, _, a), (_, _, b))| a.p.distance(b.p) <= tolerance)
    {
        return true;
    }
    let cut = |w: f64, h: f64, radii: &[f64; 4], relative: bool| {
        let base = shapes::rectangle(Rect::new(0.0, 0.0, w, h));
        let resolved = vectorcraft_doc::corners::resolve_stored_radii(&base, radii, relative);
        craft_geom::corners::cut_corners(&base, &resolved, &[]).1
    };
    let whole = |pie: &(f64, f64), mode: &shapes::EllipseMode| {
        let span = (pie.1 - pie.0).rem_euclid(360.0);
        *mode == shapes::EllipseMode::Whole
            || !(pie.0.is_finite() && pie.1.is_finite())
            || (*mode != shapes::EllipseMode::Arc && (span < 1e-9 || 360.0 - span < 1e-9))
    };
    let ellipse_pie = |pie: &(f64, f64), mode: &shapes::EllipseMode| {
        let span = (pie.1 - pie.0).rem_euclid(360.0);
        (!whole(pie, mode)).then_some((pie.0.rem_euclid(360.0), if span.min(360.0 - span) < 1e-9 { 360.0 } else { span }))
    };
    // Whole outline cuts, including open full turns, ignore the start angle.
    let outline_pie = |pie: &(f64, f64), mode: &shapes::EllipseMode| {
        let span = (pie.1 - pie.0).rem_euclid(360.0);
        if span.min(360.0 - span) < 1e-9 { None } else { ellipse_pie(pie, mode) }
    };
    let same_cut = |pie, mode, pie2, mode2| mode == mode2 && super::super::object::same_pie_angles(outline_pie(pie, mode), outline_pie(pie2, mode2));
    let same = match (old, new) {
        (
            CustomShape::Rectangle { w, h, radii, radii_relative, pie, arc_mode, .. },
            CustomShape::Rectangle { w: w2, h: h2, radii: radii2, radii_relative: relative2, pie: pie2, arc_mode: arc_mode2, .. },
        ) => cut(*w, *h, radii, *radii_relative) == cut(*w2, *h2, radii2, *relative2) && same_cut(pie, arc_mode, pie2, arc_mode2),
        (CustomShape::Ellipse { pie, arc_mode, .. }, CustomShape::Ellipse { pie: pie2, arc_mode: arc_mode2, .. }) => {
            arc_mode == arc_mode2 && super::super::object::same_pie_angles(ellipse_pie(pie, arc_mode), ellipse_pie(pie2, arc_mode2))
        }
        (
            CustomShape::Polygon { sides, spoke_ratio, rounded, pie, arc_mode, .. },
            CustomShape::Polygon { sides: sides2, spoke_ratio: spoke_ratio2, rounded: rounded2, pie: pie2, arc_mode: arc_mode2, .. },
        ) => {
            // Configured rounding suppresses stored Live Corner cuts, even when an arc leaves
            // the same number of anchors. Compare that mode before trusting the old indices.
            (sides, spoke_ratio.is_some(), rounded.abs() < 1e-9) == (sides2, spoke_ratio2.is_some(), rounded2.abs() < 1e-9)
                && polygon_corner_sources(old) == polygon_corner_sources(new)
                && same_cut(pie, arc_mode, pie2, arc_mode2)
        }
        (CustomShape::Spiral { turns, clockwise, .. }, CustomShape::Spiral { turns: turns2, clockwise: clockwise2, .. }) => {
            (turns, clockwise) == (turns2, clockwise2)
        }
        _ => false,
    };
    !same || counts(old_path) != counts(&new_path)
}

/// Source corners of the configured polygon before its outline is sliced. Rebuild the raw
/// outline with the same rounding, randomization and transform used by `CustomShape::to_path`.
fn polygon_corner_sources(shape: &CustomShape) -> Vec<Vec<usize>> {
    let mut raw = shape.clone();
    let CustomShape::Polygon { radii, pie, arc_mode, .. } = &mut raw else { return vec![] };
    radii.clear();
    *pie = (0.0, 360.0);
    *arc_mode = shapes::EllipseMode::Whole;
    let outline = raw.to_path();
    let CustomShape::Polygon { radii, kinds, radii_relative, rounded, .. } = shape else { return vec![] };
    let resolved = if rounded.abs() < 1e-9 { vectorcraft_doc::corners::resolve_stored_radii(&outline, radii, *radii_relative) } else { vec![] };
    craft_geom::corners::cut_corners(&outline, &resolved, kinds).1
}
