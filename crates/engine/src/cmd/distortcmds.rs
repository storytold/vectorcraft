//! Commands behind the distortion tools: width points, Liquify, Puppet Warp and the Perspective
//! Grid. The geometry kernels live in `vectorcraft_tools::distort` (shared with the tools).
//!
//! The perspective grid definition is document data stored under
//! `Document.unknown["perspectiveGrid"]` (read/written by [`grid_of`] / [`store_grid`]).

use std::sync::Arc;

use craft_geom::{Affine, Homography, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, EmptyInstances, Node, NodeId, NodeKind, PuppetPin, SymbolBoxes, WidthProfile, normalize_profile_start};
use vectorcraft_tools::distort::liquify::{Dabber, LiquifyParams, PathStroke, Reshaped, Sample, reach_bounds};
use vectorcraft_tools::distort::perspective::{self as persp, DrawnRun, PerspectiveGrid, Plane};
use vectorcraft_tools::distort::{
    PinSet, arap, bounds_in_perspective, check_pins_on, closed_stroke, has_closed_subpath, mesh_for, points_by_member, project_node_with, runs_round,
    smooth_closed_start, start_warp_corner_axes, stroke_owner, warp_from_rest, warp_node_with,
};

use super::edit::{duplicate_in, outermost, refuse_symbol_part, selected_roots};
use super::{
    CommandSpec, Result, Session, bad, check_numbers, check_switches, cmd, f64_req, finite_numbers, has_doc, has_selection, in_range, matrix_param,
    named_id, named_ids, number_in, number_or, object_param, ok, point_indices, point_param, str_param, switch_or, targets, text_param, u64_req,
};
use crate::EngineError;

mod perspective;

pub use perspective::perspective_click;
use perspective::{
    attach, edit_text, grid_set, grid_show, persp_draw, persp_move, persp_nudge, persp_transform, plane_match, plane_move, plane_set, release,
};
pub(crate) use perspective::{
    finish_edit_text, grid_kept, grid_of, only_grid_view_changed, perspective_rewrite, silent, store_grid, transform_again,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "stroke.widthPoint.set",
            "Width Point",
            [],
            None,
            "{id, t: 0..1 (fraction along the width profile), left, right: side widths in pt, index?: width point to edit or move, adjustAdjoining?: bool (the nearest points either side change their widths in proportion, using the sampled widths for a new point), outIndex?, outLeft, outRight: the outgoing half of the discontinuous point whose incoming half is index, single?: \"incoming\" | \"outgoing\", select?: bool (default false; when true and the stroke changed, select the edited path or compound path if it is not already covered by the selection)} → {index}. Without index a point already at t is replaced; a point moved onto another one's t joins it as a discontinuous point (on the side it came from), so the width steps there. With outIndex both halves change in one step and keep their place (t must be theirs); adjustAdjoining then changes the nearest point before from the incoming half and the nearest point after from the outgoing half. single keeps only that half's widths, leaving one continuous point. Creates a uniform profile first if needed. On a stroke whose subpaths are all closed, a width set on either of the matching points at t 0 and 1 sets both. A new point at t 0 or 1 also sets both when they match, unless the seam is smooth. When editing a matched seam, adjustAdjoining adjusts each adjoining point once. When editing one adjoining point, adjustAdjoining adjusts the matched seam once if the seam is not smooth. On a stroke whose subpaths are all closed and start at smooth anchors, the first point also adds one at the stroke's weight half a turn away, kept 0.0001 from the start (scaled with the new point if adjustAdjoining is true), and makes the seam smooth: the points at t 0 and 1 take the width of the curve through the other points at the start, later edits keep it so, adjustAdjoining looks round the loop past the start, and a point set or moved within 0.0001 of the start is placed 0.0001 from it, unless another point is already at that t. Setting the point at t 0 or 1 by its index gives both that width, and the seam is no longer smooth unless that width matches the curve there. Moving that point to another t by its index leaves the other one in place, and the two are no longer a seam; if they matched, the other keeps its widths too. A profile with the same widths at every point counts as smooth only where every subpath starts at a smooth anchor. Non-finite width factors are an error.",
            has_doc,
            width_point_set
        ),
        cmd!(
            "stroke.widthPoint.remove",
            "Delete Width Point",
            [],
            None,
            "{id, index | indices: [..], select?: bool (default false; when true and the stroke changed, select the edited path or compound path if not already covered by the selection)} remove width points (removing the last one leaves a uniform stroke). On a stroke whose subpaths are all closed, removing the point at t 0 or 1 while their widths match sets both to the stroke's weight, and the stroke is uniform once only those two are left with that weight. With a smooth seam (a profile with the same widths at every point has one only where every subpath starts at a smooth anchor), removing other points keeps the seam on the curve through the rest, and once every point left has the stroke's weight the stroke is uniform",
            has_doc,
            width_point_remove
        ),
        cmd!(
            "stroke.widthPoint.copy",
            "Copy Width Point",
            [],
            None,
            "{id, index: the width point to copy, t: 0..1 where the copy goes, select?: bool (default false; when true and the stroke changed, select the edited path or compound path if not already covered by the selection)} → {index} (Alt-drag with the Width tool). Landing on another point makes a discontinuous point, as a stroke.widthPoint.set move does",
            has_doc,
            width_point_copy
        ),
        cmd!(
            "stroke.widthProfile.set",
            "Width Profile",
            [],
            None,
            "{ids?|id?, points: [[t, left, right]…] (width factors, 1 = the stroke weight) | null = uniform, select?: bool (default false; when true and strokes changed, select the changed paths or compound paths if any is not already covered by the selection)} Selected type paths without ids or id edit their active or top stroke row; explicit item and aligned parameters are not accepted.",
            has_doc,
            width_profile_set
        ),
        cmd!(
            "stroke.widthProfile.setStart",
            "Width Profile Start",
            [],
            None,
            "{id, start: 0..1 (fraction along closed subpaths where the width profile starts; wraps modulo 1), select?: bool (default false; when true and the stroke changed, select the edited path or compound path if not already covered by the selection)} → {start}. Moves where the stroke's width profile starts along every closed subpath of a path or compound path (at least one closed subpath required; open subpaths ignore it and keep 0).",
            has_doc,
            width_profile_set_start
        ),
        cmd!(
            "object.liquify",
            "Liquify",
            [],
            None,
            "{tool: warp|twirl|pucker|bloat|scallop|crystallize|wrinkle, points: [[x,y,pressure?]…] (the brush stroke; pen pressure 0..1, default 1), diameter?|width?, height? (pt, default 100), angle? (deg clockwise: the brush's width axis from level), intensity? (0..1 or %), usePressure?: bool (each point's pressure is the intensity there), detail? (1..10), simplify?: 0..100, simplifyOn?: bool (default true; both for warp, twirl, pucker, bloat), rate? (twirl °, positive turns clockwise), complexity? (0..15), horizontal?, vertical? (wrinkle, 0..1 or %), affectAnchors?, affectIn?, affectOut?: bool (scallop, crystallize, wrinkle; default true), ids?|id? (default: selection, else every path the brush touches, in isolation mode every one in the isolated object)}",
            has_doc,
            liquify
        ),
        cmd!(
            "object.puppetWarp",
            "Puppet Warp",
            [],
            None,
            "{id?|ids? (default: selection; an object listed twice is warped once), pins: [[x,y]…] (current pin positions), moved: [[x,y]…] (targets, same length), angles?: [deg|null…] (same length: the turn the art takes around each pin, clockwise, as Alt-dragging around a pin does; null leaves it free), expand?: pt 0..1000 (3), rest?: bool, auto?: bool (as object.puppetWarp.pins reports; ignored)} as-rigid-as-possible mesh warp of anchors and handles. The mesh covers the art and about `expand` points around it. The mesh uses whole cells, so its edge is approximate. A pin off the mesh is an error and nothing changes. rest: true = the Puppet Warp tool's pins: `pins` are points on the shape the pins started from (object.puppetWarp.pins), each on the mesh of that shape, the warp replaces the previous one instead of adding to it, and the pins are kept with the document for Undo (an empty list removes them all, leaving the art as it is). A symbol edit restarts the pins only if it changes the bounds of the art the objects draw in their rest or warped shape. A fill-only edit keeps the pins on their rest shape.",
            has_doc,
            puppet_warp
        ),
        cmd!(
            "object.puppetWarp.pins",
            "Puppet Warp Pins",
            [],
            None,
            "{id?|ids? (default: selection), expand?: pt 0..1000 (3)} → {ids, pins, moved, angles, expand, rest: true, auto, leftOut?: number} the Puppet Warp pins on the art: pins = where each sits on the shape they started from, moved = where it is now, angles = the turn it holds (deg clockwise, null = free); auto: none placed yet (the tool's automatic pins: the center and the end of each limb). When no pin has moved or turned the art, leftOut counts placed pins omitted because the mesh does not cover them and appears only when positive. If a pin has moved or turned the art, the reply can include pins whose rest points are off the mesh at the requested expand. object.puppetWarp refuses those pins. Change moved/angles (or add/remove pins) and pass it back to object.puppetWarp",
            has_doc,
            puppet_pins
        ),
        cmd!(
            "perspective.grid.set",
            "Define Perspective Grid",
            [],
            None,
            "{kind?: 1|2|3, origin?: [x,y], horizon?, vpLeft?, vpRight?, vpVertical?: [x,y], distance?, cell?, extent?, height?, visible?, plane?, leftOffset?, rightOffset?, groundOffset?: pt (planes moved along their normals), name?: the preset the grid came from (\"\": custom), units?, scale?, angle?, leftColor?, rightColor?, groundColor?, opacity? (as perspective.grid.define takes them), extentRight?: pt (the extent of the right plane; null: extent), locked?: bool (Lock Grid), lockStation?: bool (Lock Station Point), snap?: bool (Snap to Grid), rulers?: bool (Show Rulers), inferred?: ignored (the reply holds it; perspective.plane.infer sets it), reproject?: bool} merge into the document's grid (the reply can be passed back). Objects in perspective stay where they are, as in the reference app; with reproject they move with the grid (each keeps its place on its plane)",
            has_doc,
            grid_set
        ),
        cmd!(
            "perspective.grid.preset",
            "Perspective Grid Preset",
            [],
            None,
            "{kind: 1|2|3 (its normal view) | name: a preset (see perspective.presets.list)} reset the grid to the preset fitted to the first artboard (and show it; attached objects stay attached). No undo step when the document already holds that grid; when only whether it shows or its active plane differs, those are set without one",
            has_doc,
            super::perspgrid::grid_preset
        ),
        cmd!(
            "perspective.grid.show",
            "Show Perspective Grid",
            [],
            Some("Cmd+Shift+I"),
            "{visible?: bool} (no param toggles). View state: not an undo step",
            has_doc,
            grid_show
        ),
        cmd!(
            "perspective.plane.set",
            "Active Perspective Plane",
            [],
            None,
            "{plane: left|right|ground|none} Plane Switching widget. View state: not an undo step",
            has_doc,
            plane_set
        ),
        cmd!(
            "perspective.attach",
            "Attach to Active Plane",
            [],
            None,
            "{ids?|id? (one that is hidden, locked or on a locked artboard is refused), onLockedArtboard?: bool (default false; allows a named object on a locked artboard if it and its ancestors are visible and unlocked), plane?: left|right|ground (default: the active plane)} project the objects onto the plane, keeping each one's proportions, its bounds' top-left corner and which way is up and right; an object already on that plane stays where it is; fails when it would take part of an object, or a corner of the box of one that moves as a whole (an image, placed document, gradient mesh, envelope, repeat or Intertwine group), past the plane's horizon",
            has_doc,
            attach
        ),
        cmd!(
            "perspective.release",
            "Release with Perspective",
            [],
            None,
            "{ids?|id? (one that is hidden, locked or on a locked artboard is refused)} detach from the grid (geometry unchanged)",
            has_doc,
            release
        ),
        cmd!(
            "perspective.move",
            "Move in Perspective",
            [],
            None,
            "{ids?|id? (default: the selection. Leave out objects past their plane's horizon only if another selected object has bounds on its plane or is outside perspective. An empty group in perspective does not count. Without copy, a named one that is hidden, locked or on a locked artboard is refused), onLockedArtboard?: bool (default false; allows a named object on a locked artboard if it and its ancestors are visible and unlocked), from: [x,y], to: [x,y], plane?: left|right|ground|none (defaults to the active plane, with no fallback attachment when the plane is `none`), copy?: bool (move copies, as Alt-dragging does), perpendicular?: bool (move along the plane's normal instead, as pressing 5 while dragging does), snap?: bool (default: View › Perspective Grid › Snap to Grid), constrain?: bool (default false; constrain each in-plane move to its plane's nearest axis or 45° diagonal), skipPastHorizon?: bool (apply the horizon rule when neither ids nor id is given. Default true. A saved step without it skips this filter.)} slide objects within their own planes (unattached objects attach to `plane`/the active plane first); snapping pulls the nearer edge of the first plane's joint bounds toward a gridline within a quarter cell while preserving the constrained direction, and moves every object on that plane, at any depth, by the same plane offset; fails past the plane's horizon as perspective.attach does; Transform Again repeats it → {ids, skipped?: [{id, reason}] (the selected objects left as they are), warning?}",
            has_doc,
            persp_move
        ),
        cmd!(
            "perspective.draw",
            "Draw in Perspective",
            [],
            None,
            "{command: shape.* id, params, plane?, snap?: bool (default: Snap to Grid), at?: [x, y] (a point of the plane the shape lies on, as the tool gives it)} run a shape command and attach the result to the plane: with `at`, at its size in plane units from there; without it, keeping the top-left and bottom-right corners of its box in place, or the two ends of a shape.line or shape.arc (snapping them to gridlines within a quarter cell; corners that would snap to the same gridline keep their distance, and so do the ends of a line on its longer axis); a level or upright line starts where it was drawn (or on the gridlines it snaps to) and lies along the plane's axis, unless that would shrink it to a point or put it beyond the horizon; an arc with a rotation that snapping would flatten moves onto the gridlines whole; a line or an arc that joins an open path (its `join`) is an error",
            has_doc,
            persp_draw
        ),
        cmd!(
            "perspective.transform",
            "Transform in Perspective",
            [],
            None,
            "{ids?|id? (default: the selection. Leave out objects past their plane's horizon only if another selected object has bounds on its plane or is outside perspective. An empty group in perspective does not count. Without copy, a named one that is hidden, locked or on a locked artboard is refused), matrix: [a,b,c,d,e,f] (affine map in plane coordinates, points: u along the plane, v up or away), depth?: pt to move along the plane's normal (default 0), copy?: bool, plane?: left|right|ground|none (defaults to the active plane, with no fallback attachment when the plane is `none`), onePlane?: bool (transform only the objects on the plane of the first object in perspective with measurable bounds on its plane, or every target if none has measurable bounds; default: on without ids and id for a matrix that does more than move, otherwise off; a saved step without it transforms them all), skipPastHorizon?: bool (as perspective.move's)} transform objects within their own planes (Perspective Selection tool handles; unattached objects that `onePlane` does not leave out attach to `plane`/the active plane first); fails past the plane's horizon as perspective.attach does; Transform Again repeats it → {ids, skipped?: [{id, reason}] (the selected objects left as they are), warning?}",
            has_doc,
            persp_transform
        ),
        cmd!(
            "perspective.nudge",
            "Nudge in Perspective",
            [],
            None,
            "{dx, dy: arrow direction (-1, 0 or 1), big?: bool (×10), fine?: bool (÷10; with big, one increment), copy?: bool, wholeCompounds?: bool (a selected member in perspective moves the whole compound path also when that path is not in perspective, and the first object in paint order, not in the selection, gives the plane the step is measured on; default false: the member moves alone; a saved step without it plays as true), skipPastHorizon?: bool (as perspective.move's)} move the selection in perspective, less its objects that reach past their plane's horizon, by the keyboard increment (Snap to Grid doesn't apply), as the arrow keys do with the Perspective Selection tool → {ids, skipped?: [{id, reason}] (the selected objects left as they are), warning?}; an error when none of the objects it moves has bounds on a plane",
            has_selection,
            persp_nudge
        ),
        cmd!(
            "perspective.plane.move",
            "Move Plane",
            [],
            None,
            "{plane?: left|right|ground (default: the active plane), offset?: pt (where along its normal; 0 is its place in the grid's definition) | by?: pt, objects?: none|move|copy (default none: the objects on the plane stay; move: they move with it, as Shift-dragging a plane widget does; copy: copies of them do, as Alt-dragging does; fails when an object would go past the plane's horizon, as perspective.attach does)} → {plane, offset, ids}",
            has_doc,
            plane_move
        ),
        cmd!(
            "perspective.plane.matchObject",
            "Move Plane to Match Object",
            [],
            None,
            "{id? (default: the first selected object)} move the plane the object is attached to onto the object and make it the active plane → {plane, offset}",
            has_doc,
            plane_match
        ),
        cmd!(
            "perspective.editText",
            "Edit Text",
            [],
            None,
            "{id? (default: the selected type; type that is hidden, locked or on a locked artboard is refused)} Object › Perspective › Edit Text: show type in perspective flat where it is drawn, in isolation mode, to edit it (text.* commands, the Type tool); exiting isolation (object.exitIsolation, Esc) projects it again; refused while an opacity mask is edited → {id}",
            super::maskedit::outside_mask_editing,
            edit_text
        ),
    ]
}

// ---------- width points ----------

fn uniform() -> WidthProfile {
    WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }
}

/// Width points closer than this (in t) are at the same place: a discontinuous point.
const SAME_T: f64 = 1e-6;

/// The outgoing half of the discontinuous width point whose incoming half is point `a`: point `a`
/// and the next one are the two halves when they are the only points within 1e-6 (in t) of `a`'s
/// place. None when `a` is out of range or not such an incoming half.
pub fn width_point_pair(points: &[(f64, f64, f64)], a: usize) -> Option<usize> {
    let t = points.get(a)?.0;
    let at: Vec<usize> = (0..points.len()).filter(|i| (points[*i].0 - t).abs() <= SAME_T).collect();
    (at == [a, a + 1]).then_some(a + 1)
}

/// The stroke of `id` that width point commands edit (a compound path's for its members).
fn stroke_mut(d: &mut Document, id: NodeId) -> Result<&mut vectorcraft_doc::StrokeLayer> {
    let id = stroke_owner(d, id);
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    n.appearance.stroke_mut().ok_or_else(|| EngineError::Other("the object has no stroke".into()))
}

/// [`stroke_mut`], which must have a weight.
fn weighted_stroke(d: &mut Document, id: NodeId) -> Result<&mut vectorcraft_doc::StrokeLayer> {
    let st = stroke_mut(d, id)?;
    if st.width <= 0.0 {
        return Err(EngineError::Other("the stroke has no weight".into()));
    }
    Ok(st)
}

/// The `index` param (none when absent or null), checked against the points of `prof`: a malformed
/// one is refused like one out of range, never wrapped round or taken as missing.
fn point_index(p: &Value, prof: &WidthProfile, cmd: &str) -> Result<Option<usize>> {
    let Some(v) = p.get("index").filter(|v| !v.is_null()) else { return Ok(None) };
    match point_indices(&json!([v])).and_then(|i| i.first().copied()) {
        Some(i) if i < prof.points.len() => Ok(Some(i)),
        _ => Err(bad(cmd, "no such width point")),
    }
}

/// Insert width point `pt` in order. Landing on another point's position makes a discontinuous
/// point: `pt` snaps to it and takes the side it came from (`from_below`: before it), replacing
/// that side of a discontinuous point already there. → where it landed.
fn place(points: &mut Vec<(f64, f64, f64)>, mut pt: (f64, f64, f64), from_below: bool) -> usize {
    let at: Vec<usize> = (0..points.len()).filter(|i| (points[*i].0 - pt.0).abs() <= SAME_T).collect();
    let (Some(&first), Some(&last)) = (at.first(), at.last()) else {
        let pos = points.iter().position(|q| q.0 > pt.0).unwrap_or(points.len());
        points.insert(pos, pt);
        return pos;
    };
    pt.0 = points[first].0;
    let pair = at.len() > 1;
    let pos = match (from_below, pair) {
        (true, _) => first,
        (false, true) => last,
        (false, false) => last + 1,
    };
    if pair {
        points.remove(pos);
    }
    points.insert(pos, pt);
    pos
}

/// Adjust Adjoining Width Points: point `i` changes from `old` to `new` widths, and the nearest
/// points farther than [`SAME_T`] from place `t` on the sides `sides` names (before, after)
/// change in proportion (by the same amount from zero). A matched seam counts as one point.
fn adjust_adjoining(
    points: &mut [(f64, f64, f64)],
    i: usize,
    t: f64,
    old: (f64, f64, f64),
    new: (f64, f64, f64),
    sides: [bool; 2],
    seam: Option<(usize, usize)>,
) {
    let partner = seam.and_then(|(a, b)| {
        if i == a {
            Some(b)
        } else if i == b {
            Some(a)
        } else {
            None
        }
    });
    let adjoining = |j: &usize| Some(*j) != partner && (points[*j].0 - t).abs() > SAME_T;
    let before = (0..i).rev().find(adjoining).filter(|_| sides[0]);
    let after = (i + 1..points.len()).find(adjoining).filter(|&j| sides[1] && seam.is_none_or(|(a, b)| before != Some(a) || j != b));
    for j in before.into_iter().chain(after) {
        let q = &mut points[j];
        (q.1, q.2) = (scale_width(q.1, old.1, new.1), scale_width(q.2, old.2, new.2));
    }
}

/// [`adjust_adjoining`] on a profile whose seam pair `ends` is smooth
/// ([`WidthProfile::smooth_seam`]): the pair is not a point of its own, so the nearest point on
/// each side is looked for round the loop past it, and a point that is nearest on both sides
/// changes once.
fn adjust_adjoining_round(
    points: &mut [(f64, f64, f64)],
    i: usize,
    t: f64,
    old: (f64, f64, f64),
    new: (f64, f64, f64),
    sides: [bool; 2],
    (a, b): (usize, usize),
) {
    let far = |j: &usize| *j != a && *j != b && *j != i && (points[*j].0 - t).abs() > SAME_T;
    let before = (0..i).rev().find(far).or_else(|| (i + 1..points.len()).rev().find(far)).filter(|_| sides[0]);
    let after = (i + 1..points.len()).find(far).or_else(|| (0..i).find(far)).filter(|j| sides[1] && Some(*j) != before);
    for j in before.into_iter().chain(after) {
        let q = &mut points[j];
        (q.1, q.2) = (scale_width(q.1, old.1, new.1), scale_width(q.2, old.2, new.2));
    }
}

/// Width factor `v` of a point next to one that changes from `o` to `n`: in proportion, or by the
/// same amount when `o` is zero, never below zero.
fn scale_width(v: f64, o: f64, n: f64) -> f64 {
    let width = if o > 1e-9 {
        let product = v * n;
        if product.is_finite() {
            // Keep the existing rounding, including small products that n/o would lose.
            product / o
        } else {
            // With finite nonnegative factors, an overflowing product has both factors
            // above one. Divide the larger first so this fallback cannot underflow.
            (v.max(n) / o) * v.min(n)
        }
    } else {
        v + n - o
    };
    width.max(0.0)
}

/// Whether `a` and `b` hold the same width points, each place and width within a rounding error
/// (1e-9).
fn same_points(a: Option<&WidthProfile>, b: Option<&WidthProfile>) -> bool {
    let near = |p: &(f64, f64, f64), q: &(f64, f64, f64)| (p.0 - q.0).abs() <= 1e-9 && (p.1 - q.1).abs() <= 1e-9 && (p.2 - q.2).abs() <= 1e-9;
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.points.len() == b.points.len() && a.points.iter().zip(&b.points).all(|(p, q)| near(p, q)),
        _ => false,
    }
}

/// Set both halves of the discontinuous point whose incoming half is `i` and outgoing half `j` to
/// the widths of `inc` and `out` (their places are ignored: the point keeps its place). With
/// `single` (`true` for the outgoing half) only that half's widths remain, as one continuous point.
/// With `adjust`, the nearest point before changes with the incoming half and the nearest point after
/// with the outgoing half, once each; `round` is the seam pair when it is smooth, which the nearest
/// points are looked for past. → the index of the point (its incoming half).
fn set_pair(
    points: &mut Vec<(f64, f64, f64)>,
    (i, inc): (usize, (f64, f64, f64)),
    (j, out): (usize, (f64, f64, f64)),
    adjust: bool,
    single: Option<bool>,
    round: Option<(usize, usize)>,
) -> Result<usize> {
    const C: &str = "stroke.widthPoint.set";
    if width_point_pair(points, i) != Some(j) {
        return Err(bad(C, "`index` and `outIndex` must be the two halves of one discontinuous width point"));
    }
    let at = points[i].0;
    let (old_in, old_out) = (points[i], points[j]);
    if (old_in.0 - inc.0).abs() > SAME_T {
        return Err(bad(C, "a discontinuous width point keeps its place"));
    }
    let (new_in, new_out) = match single {
        None => ((old_in.0, inc.1, inc.2), (old_out.0, out.1, out.2)),
        Some(false) => ((old_in.0, inc.1, inc.2), (old_in.0, inc.1, inc.2)),
        Some(true) => ((old_in.0, out.1, out.2), (old_in.0, out.1, out.2)),
    };
    // Both halves measure their neighbors from the point's place, so a point within SAME_T of the
    // outgoing half but not of that place is the point after the pair.
    if adjust {
        // A lone neighbor changes with the incoming half if it changed.
        let shared = round
            .is_some_and(|(a, b)| points.iter().enumerate().filter(|(k, p)| *k != a && *k != b && (p.0 - at).abs() > SAME_T).take(2).count() == 1);
        let incoming_changed = old_in != new_in;
        for (k, old, new, sides) in [(i, old_in, new_in, [true, false]), (j, old_out, new_out, [false, true])] {
            if shared && (k == i) != incoming_changed {
                continue;
            }
            match round {
                Some(ends) => adjust_adjoining_round(points, k, at, old, new, sides, ends),
                None => adjust_adjoining(points, k, at, old, new, sides, None),
            }
        }
    }
    points[i] = new_in;
    points[j] = new_out;
    if single.is_some() {
        points.remove(j);
    }
    Ok(i)
}

/// The seam pair of `prof` ([`WidthProfile::seam`]) on a stroke whose subpaths are all closed
/// (`closed`), when its two points have the same widths: the two are one place, so they act as one
/// point. → their widths.
fn matched_seam(prof: &WidthProfile, closed: bool) -> Option<(f64, f64)> {
    WidthProfile::matched_seam(&prof.points).filter(|_| closed)
}

/// Run `f` on a copy of the document and commit it as one undo step (`label`) only when `f`
/// reports changes. When `select` is set and the edited stroke's owner is not already covered by
/// `sel`, select it inside the same edit step so Cancel and Undo restore the prior selection.
fn edit_width(s: &mut Session, label: &str, id: NodeId, select: bool, f: impl FnOnce(&mut Document) -> Result<usize>) -> Result<usize> {
    let mut d = (*s.doc()?.doc).clone();
    let n = f(&mut d)?;
    if n > 0 {
        s.edit(label, |doc, sel| {
            *doc = d;
            if select {
                let owner = stroke_owner(doc, id);
                if !sel.contains_object(doc, owner) {
                    sel.set([owner]);
                }
            }
            Ok(())
        })?;
    }
    Ok(n)
}

fn width_point_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthPoint.set";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let t = in_range(f64_req(p, "t", C)?, "t", (0.0, 1.0), C)?;
    let (left, right) = (f64_req(p, "left", C)?, f64_req(p, "right", C)?);
    if !(left.is_finite() && right.is_finite()) || left < 0.0 || right < 0.0 || left.max(right) > 1.0e5 {
        return Err(bad(C, "left/right must be non-negative widths"));
    }
    let adjust = switch_or(p, "adjustAdjoining", false, C)?;
    let select = switch_or(p, "select", false, C)?;
    let single = match text_param(p, "single", C)? {
        None => None,
        Some(side @ ("incoming" | "outgoing")) => Some(side == "outgoing"),
        Some(_) => return Err(bad(C, "`single` must be `incoming` or `outgoing`")),
    };
    // The outgoing half of a discontinuous point: its index and side widths (points).
    // `single`, `outLeft` or `outRight` without `outIndex` is refused as a missing `outIndex`.
    let out_widths = ["outLeft", "outRight"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    let out = match p.get("outIndex") {
        None | Some(Value::Null) if single.is_none() && !out_widths => None,
        _ => {
            let j = usize::try_from(u64_req(p, "outIndex", C)?).map_err(|_| bad(C, "no such width point"))?;
            let (l, r) = (f64_req(p, "outLeft", C)?, f64_req(p, "outRight", C)?);
            if !(l.is_finite() && r.is_finite()) || l < 0.0 || r < 0.0 || l.max(r) > 1.0e5 {
                return Err(bad(C, "left/right must be non-negative widths"));
            }
            Some((j, l, r))
        }
    };
    // When the profile comes out as it was, within a rounding error (1e-9), the document and its undo
    // history stay as they are.
    let mut pos = 0;
    edit_width(s, "Width Point", id, select, |d| {
        let owner = stroke_owner(d, id);
        let closed = closed_stroke(d, owner);
        let adding = p.get("index").is_none_or(Value::is_null) && out.is_none();
        let smooth_start = closed
            && adding
            && d.node(owner).and_then(|n| n.appearance.stroke()).is_some_and(|st| st.profile.is_none())
            && smooth_closed_start(d, owner);
        let runs_round = runs_round(d, owner);
        let st = weighted_stroke(d, id)?;
        let before = st.profile.clone();
        let activates_brush_profile = st.brush.is_some() && !st.brush_uses_width_profile;
        let half = st.width / 2.0;
        let fresh = st.profile.is_none();
        if fresh {
            st.profile_start = 0.0;
        }
        let mut prof = st.profile.take().unwrap_or_else(uniform);
        let index = point_index(p, &prof, C)?;
        // Setting a seam point by its index sets the pair; any other edit keeps a smooth seam on
        // the loop through the points, a point at the start being one of them.
        let on_seam = index.is_some_and(|i| prof.seam().is_some_and(|(a, b)| i == a || i == b));
        let first = fresh && smooth_start && index.is_none() && out.is_none();
        let round = (first || (runs_round && !on_seam)).then(|| prof.seam()).flatten();
        let opposite = WidthProfile::off_seam((t + 0.5).rem_euclid(1.0));
        // A point that keeps its place stays there, however near the start it is, and one put on
        // another point lands on it.
        let stays = index.is_some_and(|i| (prof.points[i].0 - t).abs() <= SAME_T);
        let t = if round.is_some() && !stays { prof.place_off_seam(t) } else { t };
        let pt = (t, left / half, right / half);
        if !half.is_finite() || half <= 0.0 || !pt.1.is_finite() || !pt.2.is_finite() {
            return Err(bad(C, "width factors must be finite"));
        }
        // The first point on a closed path that starts smoothly keeps the stroke's weight half a
        // turn away, and the width runs round the loop through the two.
        if first {
            place(&mut prof.points, (opposite, 1.0, 1.0), true);
        }
        // Taken again for the new point: the pair stays first and last.
        let round = round.and_then(|_| prof.seam());
        let seam = matched_seam(&prof, closed).filter(|_| round.is_none());
        let partner = |prof: &WidthProfile, i| {
            seam.and_then(|_| prof.seam()).and_then(|(a, b)| match (i == a, i == b) {
                (true, _) => Some(b),
                (_, true) => Some(a),
                _ => None,
            })
        };
        pos = match (index, out) {
            (None, Some(_)) => return Err(bad(C, "missing index")),
            (Some(i), Some((j, l, r))) => {
                let out = (t, l / half, r / half);
                if !out.1.is_finite() || !out.2.is_finite() {
                    return Err(bad(C, "width factors must be finite"));
                }
                set_pair(&mut prof.points, (i, pt), (j, out), adjust, single, round)?
            }
            (Some(i), None) => {
                let old = prof.points[i];
                if adjust {
                    if let Some(ends) = round {
                        adjust_adjoining_round(&mut prof.points, i, old.0, old, pt, [true, true], ends);
                    } else {
                        let ends = seam.and_then(|_| prof.seam());
                        adjust_adjoining(&mut prof.points, i, old.0, old, pt, [true, true], ends);
                    }
                }
                if (old.0 - t).abs() <= SAME_T {
                    // Widths only: it keeps its place (and its side of a discontinuous point).
                    prof.points[i] = (old.0, pt.1, pt.2);
                    i
                } else {
                    prof.points.remove(i);
                    place(&mut prof.points, pt, old.0 < t)
                }
            }
            (None, None) => {
                let old = adjust.then(|| prof.at(t));
                prof.points.retain(|q| (q.0 - t).abs() > SAME_T);
                let i = place(&mut prof.points, pt, true);
                if let Some((left, right)) = old {
                    // The seam pair stays first and last, so a new point inside leaves its indices.
                    if let Some(ends) = round.and_then(|_| prof.seam()) {
                        adjust_adjoining_round(&mut prof.points, i, pt.0, (t, left, right), pt, [true, true], ends);
                    } else {
                        let ends = seam.and_then(|_| prof.seam());
                        adjust_adjoining(&mut prof.points, i, pt.0, (t, left, right), pt, [true, true], ends);
                    }
                }
                i
            }
        };
        if round.is_some() {
            WidthProfile::snap_seam(&mut prof.points);
        }
        if let Some(old) = seam {
            let other = partner(&prof, pos);
            let edited = prof.points[pos];
            // Adjust the neighbor across the seam once, even if it adjoins both endpoints.
            if adjust && let Some(other) = other {
                let neighbor = |i: usize, partner: usize| {
                    let at = prof.points[i].0;
                    let far = |j: &usize| *j != partner && (prof.points[*j].0 - at).abs() > SAME_T;
                    if i < partner { (i + 1..prof.points.len()).find(far) } else { (0..i).rev().find(far) }
                };
                if neighbor(pos, other) != neighbor(other, pos) {
                    let at = prof.points[other].0;
                    let ends = (pos.min(other), pos.max(other));
                    adjust_adjoining(&mut prof.points, other, at, (at, old.0, old.1), edited, [other > pos, other < pos], Some(ends));
                }
            }
            WidthProfile::rejoin_seam(&mut prof.points, old, other.map(|_| (edited.1, edited.2)));
        }
        // Validate on edit_counted's copy: a failed adjoining adjustment must not change
        // the document, its dirty state or either side of its history.
        if prof.points.iter().any(|p| !p.1.is_finite() || !p.2.is_finite()) {
            return Err(bad(C, "width factors must be finite"));
        }
        let changed = !same_points(Some(&prof), before.as_ref());
        st.profile = Some(prof);
        st.brush_uses_width_profile = true;
        Ok(usize::from(changed || activates_brush_profile))
    })?;
    Ok(json!({ "index": pos }))
}

fn width_point_copy(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthPoint.copy";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let t = in_range(f64_req(p, "t", C)?, "t", (0.0, 1.0), C)?;
    let select = switch_or(p, "select", false, C)?;
    // When the profile comes out as it was (the copy replaces a side of a discontinuous point that has
    // its widths already), the document and its undo history stay as they are.
    let mut pos = 0;
    edit_width(s, "Copy Width Point", id, select, |d| {
        let round = runs_round(d, stroke_owner(d, id));
        let st = weighted_stroke(d, id)?;
        let before = st.profile.clone();
        if st.profile.is_none() {
            st.profile_start = 0.0;
        }
        let mut prof = st.profile.take().unwrap_or_else(uniform);
        let i = point_index(p, &prof, C)?.ok_or_else(|| bad(C, "missing index"))?;
        // A copy keeps a smooth seam on the loop through the points, itself among them.
        let t = if round { prof.place_off_seam(t) } else { t };
        let (from, l, r) = prof.points[i];
        pos = place(&mut prof.points, (t, l, r), from < t);
        if round {
            WidthProfile::snap_seam(&mut prof.points);
        }
        st.profile = Some(prof);
        let changed = st.profile != before;
        if changed {
            st.brush_uses_width_profile = true;
        }
        Ok(usize::from(changed))
    })?;
    Ok(json!({ "index": pos }))
}

fn width_point_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthPoint.remove";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let select = switch_or(p, "select", false, C)?;
    let indices = match (p.get("indices"), p.get("index")) {
        (Some(a), _) => point_indices(a),
        (None, Some(i)) => point_indices(&json!([i])),
        (None, None) => return Err(bad(C, "missing index")),
    };
    // A malformed index fails the whole delete instead of being dropped while the others go.
    let mut indices = indices.ok_or_else(|| bad(C, "no such width point"))?;
    indices.sort_unstable();
    indices.dedup();
    // When nothing changes (a seam point deleted that already has the stroke's weight), the document
    // and its undo history stay as they are.
    edit_width(s, "Delete Width Point", id, select, |d| {
        let owner = stroke_owner(d, id);
        let (closed, runs_round) = (closed_stroke(d, owner), runs_round(d, owner));
        let st = stroke_mut(d, id)?;
        let before = st.profile.clone();
        let fits = |pr: &&mut WidthProfile| indices.last().is_some_and(|i| *i < pr.points.len());
        let prof = st.profile.as_mut().filter(fits).ok_or_else(|| bad(C, "no such width point"))?;
        // On a closed stroke a matched seam pair is one place: deleting either of its points gives
        // both the stroke's own weight back.
        let seam = prof.seam().filter(|_| matched_seam(prof, closed).is_some());
        let resets = seam.is_some_and(|(a, b)| indices.iter().any(|i| *i == a || *i == b));
        let round = runs_round && !resets;
        for i in indices.iter().rev() {
            if !seam.is_some_and(|(a, b)| *i == a || *i == b) {
                prof.points.remove(*i);
            }
        }
        // A smooth seam stays on the loop through the points that are left. Once none is left, or
        // they all have the stroke's weight, the stroke is uniform again.
        if round {
            WidthProfile::snap_seam(&mut prof.points);
            if prof.points.len() == 2 || prof.points.iter().all(|q| (q.1 - 1.0).abs() <= 1e-12 && (q.2 - 1.0).abs() <= 1e-12) {
                prof.points.clear();
            }
        }
        // The seam pair is the first and the last point, before and after the others go.
        if resets {
            if let Some(q) = prof.points.first_mut() {
                (q.1, q.2) = (1.0, 1.0);
            }
            if let Some(q) = prof.points.last_mut() {
                (q.1, q.2) = (1.0, 1.0);
            }
        }
        // Only the seam pair at the stroke's weight left: the stroke is uniform again, as when the
        // last point goes.
        if seam.is_some() && prof.points.len() == 2 && prof.seam_is_weight() {
            prof.points.clear();
        }
        if prof.points.is_empty() {
            st.set_width_profile(None);
        }
        let changed = st.profile != before;
        if changed && st.profile.is_some() {
            st.brush_uses_width_profile = true;
        }
        Ok(usize::from(changed))
    })?;
    ok()
}

/// Set or clear variable width on selected strokes, using the active or top stroke of selected
/// type paths unless non-null object targets are given. Unchanged strokes record no undo step.
fn width_profile_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.set";
    let select = switch_or(p, "select", false, C)?;
    let profile = match p.get("points") {
        None => return Err(bad(C, "missing points")),
        Some(Value::Null) => None,
        Some(Value::Array(a)) if a.is_empty() => None,
        Some(Value::Array(a)) => {
            let mut pts = vec![];
            for q in a {
                let v: Vec<f64> = q.as_array().and_then(|x| x.iter().map(Value::as_f64).collect()).unwrap_or_default();
                if v.len() != 3 || v.iter().any(|x| !x.is_finite()) || v[1] < 0.0 || v[2] < 0.0 {
                    return Err(bad(C, "points must be [t, left, right] with non-negative widths"));
                }
                pts.push((v[0].clamp(0.0, 1.0), v[1], v[2]));
            }
            pts.sort_by(|a, b| a.0.total_cmp(&b.0));
            Some(WidthProfile { points: pts })
        }
        _ => return Err(bad(C, "points must be an array or null")),
    };
    let type_paths = super::typepath::targets(s, p)?;
    if !type_paths.is_empty() {
        let _ = super::appearance::item_target(s, p, C)?;
        let index = super::typepath::item(s, p, &type_paths, false, C)?;
        super::typepath::edit(s, &type_paths, "Width Profile", |ap, _, _| {
            if let Some(st) = ap.stroke_at_mut(index) {
                st.set_width_profile(profile.clone());
            }
            Ok(())
        })?;
        return ok();
    }
    let doc = &s.doc()?.doc;
    let mut ids: Vec<NodeId> = targets(s, p)?.into_iter().map(|id| stroke_owner(doc, id)).collect();
    ids.sort_unstable();
    ids.dedup();
    let changes_profile = |st: &vectorcraft_doc::StrokeLayer| {
        st.profile != profile
            || if profile.is_some() {
                st.brush.is_some() && !st.brush_uses_width_profile
            } else {
                st.brush_uses_width_profile || st.profile_start != 0.0
            }
    };
    // When every stroke already has the requested profile and size source, there is no edit.
    if ids.iter().all(|id| doc.node(*id).is_some_and(|n| n.appearance.stroke().is_none_or(|st| !changes_profile(st)))) {
        return ok();
    }
    s.edit("Width Profile", |d, sel| {
        let mut changed = vec![];
        for id in &ids {
            let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            if let Some(st) = n.appearance.stroke_mut()
                && changes_profile(st)
            {
                st.set_width_profile(profile.clone());
                changed.push(*id);
            }
        }
        if select && !changed.is_empty() && changed.iter().any(|id| !sel.contains_object(d, *id)) {
            sel.set(changed.iter().copied());
        }
        Ok(())
    })?;
    ok()
}

fn width_profile_set_start(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "stroke.widthProfile.setStart";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let raw = f64_req(p, "start", C)?;
    if !raw.is_finite() {
        return Err(bad(C, "`start` must be a finite number"));
    }
    let select = switch_or(p, "select", false, C)?;
    let start = normalize_profile_start(raw);
    edit_width(s, "Width Profile Start", id, select, |d| {
        let owner = stroke_owner(d, id);
        if !has_closed_subpath(d, owner) {
            return Err(bad(C, "path must have a closed subpath"));
        }
        let st = weighted_stroke(d, id)?;
        if st.profile.is_none() {
            return Err(bad(C, "stroke has no width profile"));
        }
        if st.profile_start_norm() == start && (st.brush.is_none() || st.brush_uses_width_profile) {
            return Ok(0);
        }
        st.profile_start = start;
        st.brush_uses_width_profile = true;
        Ok(1)
    })?;
    Ok(json!({ "start": start }))
}

// ---------- liquify ----------

fn points_of(p: &Value, key: &str) -> Option<Vec<Point>> {
    p.get(key)?.as_array()?.iter().map(|q| Some(Point::new(q.get(0)?.as_f64()?, q.get(1)?.as_f64()?))).collect()
}

/// A stroke's `[[x, y, pressure?]…]` samples (pressure 0..1, default 1).
fn samples_of(p: &Value, key: &str) -> Option<Vec<Sample>> {
    p.get(key)?
        .as_array()?
        .iter()
        .map(|q| Some((Point::new(q.get(0)?.as_f64()?, q.get(1)?.as_f64()?), q.get(2).map_or(Some(1.0), Value::as_f64)?)))
        .collect()
}

/// What a liquify stroke may reach: the paths it can edit, each with the box no dab outside
/// changes it ([`reach_bounds`]), and the objects it leaves as they are (type, symbols, images,
/// graphs, meshes, and envelopes, repeats and blends with their contents), each with the box of
/// its art ([`EmptyInstances::drawn_box`]) and what it is. Hidden and locked objects, the art on a
/// locked artboard, guides, and instances of a symbol that is missing or draws nothing are neither.
#[derive(Default)]
struct Targets {
    paths: Vec<(NodeId, Rect)>,
    blocked: Vec<(NodeId, Rect, &'static str)>,
    /// Every object measured (selected roots may hold each other, or be parts of one object that
    /// is left alone).
    seen: std::collections::HashSet<NodeId>,
}

/// What `n` is when Liquify can't distort it (and doesn't look inside it).
fn not_liquified(n: &Node) -> Option<&'static str> {
    Some(match &n.kind {
        NodeKind::Group { .. } if n.extras().graph.is_some() => "graphs",
        NodeKind::Text(_) => "type",
        NodeKind::SymbolInstance { .. } => "symbols",
        NodeKind::Image(_) => "images",
        NodeKind::Mesh(_) => "meshes",
        NodeKind::Envelope { .. } => "envelopes",
        NodeKind::Repeat(_) => "repeats",
        NodeKind::PlacedDocument(_) => "placed documents",
        NodeKind::Blend { .. } => "blends",
        _ => return None,
    })
}

impl Targets {
    /// The targets under `roots` (the selection), or with none every visible object.
    fn of(d: &Document, roots: &[NodeId]) -> Self {
        let mut t = Self::default();
        let locks = d.locked_artboards();
        let mut symbols = EmptyInstances::new(d, &[]);
        if roots.is_empty() {
            d.layers.iter().for_each(|l| t.visit(l, &locks, &mut symbols));
            return t;
        }
        let editable = |id| d.is_editable_with(&locks, id);
        for r in roots {
            let (Some(n), Some(chain)) = (d.node(*r), d.ancestry(*r)) else { continue };
            if !editable(*r) {
                continue;
            }
            // Inside a graph, an envelope, a repeat or a blend: that object is what is left alone.
            match chain.iter().filter_map(|a| d.node(*a)).find_map(|a| Some((a, not_liquified(a)?))) {
                Some((a, what)) => t.block(a, what, &mut symbols),
                None => t.visit(n, &locks, &mut symbols),
            }
        }
        t
    }

    fn block(&mut self, n: &Node, what: &'static str, symbols: &mut EmptyInstances) {
        if self.seen.insert(n.id)
            && let Some(b) = symbols.drawn_box(n)
        {
            self.blocked.push((n.id, b, what));
        }
    }

    fn visit(&mut self, n: &Node, locks: &vectorcraft_doc::LockedArtboards, symbols: &mut EmptyInstances) {
        if !n.visible || n.locked {
            return;
        }
        if let Some(what) = not_liquified(n) {
            return self.block(n, what, symbols);
        }
        match &n.kind {
            NodeKind::Path { guide: false, path, .. } => {
                if let Some(b) = reach_bounds(path)
                    && self.seen.insert(n.id)
                {
                    self.paths.push((n.id, b));
                }
            }
            // The objects of a layer on a locked artboard, members and all, are left out.
            _ => n.children().into_iter().flatten().filter(|c| !(n.is_layer() && locks.holds(c))).for_each(|c| self.visit(c, locks, symbols)),
        }
    }
}

/// Does a dab with box `bb` reach `b`?
fn reaches(bb: Rect, b: Rect) -> bool {
    b.inflate(1e-6, 1e-6).intersect(bb).area() > 0.0
}

/// A liquify stroke being applied: its dabs and the paths they reached so far, so a longer stroke
/// (the next sample of a drag) applies only the dabs it adds. It belongs to one document snapshot
/// (`base`, held so the pointer can't be reused) and one set of other parameters (`key`).
pub(crate) struct LiquifyStroke {
    base: Arc<Document>,
    key: Value,
    prm: LiquifyParams,
    dabs: Dabber,
    targets: Targets,
    /// The paths reached, by their index in `targets.paths`.
    paths: Vec<(usize, PathStroke)>,
    /// The objects left alone that the brush passed over, by their index in `targets.blocked`.
    skipped: Vec<usize>,
    /// Which of `targets.paths` and `targets.blocked` the brush reached.
    reached: (Vec<bool>, Vec<bool>),
}

impl LiquifyStroke {
    fn new(base: Arc<Document>, key: Value, prm: LiquifyParams, roots: &[NodeId]) -> Self {
        let targets = Targets::of(&base, roots);
        let reached = (vec![false; targets.paths.len()], vec![false; targets.blocked.len()]);
        Self { base, key, prm, dabs: Dabber::new(&prm), targets, paths: vec![], skipped: vec![], reached }
    }

    /// Start the targets dab box `bb` reaches.
    fn reach(&mut self, bb: Rect) {
        for (i, (id, b)) in self.targets.paths.iter().enumerate() {
            if let Some(r) = self.reached.0.get_mut(i).filter(|r| !**r && reaches(bb, *b)) {
                *r = true;
                let Some(path) = self.base.node(*id).and_then(|n| n.path_data()) else { continue };
                self.paths.push((i, PathStroke::new(path.clone(), id.0)));
            }
        }
        for (i, (_, b, _)) in self.targets.blocked.iter().enumerate() {
            if let Some(r) = self.reached.1.get_mut(i).filter(|r| !**r && reaches(bb, *b)) {
                *r = true;
                self.skipped.push(i);
            }
        }
    }

    /// Add `samples` to the stroke and apply the dabs they make.
    fn extend(&mut self, samples: &[Sample]) {
        let from = self.dabs.dabs.len();
        for s in samples {
            self.dabs.push(*s);
        }
        for i in from..self.dabs.dabs.len() {
            if let Some(c) = self.dabs.dabs.get(i).map(|d| d.c) {
                self.reach(self.prm.brush_bounds(c));
            }
        }
        if let Some(t) = self.dabs.tail() {
            self.reach(self.prm.brush_bounds(t.c));
        }
        for (_, ps) in &mut self.paths {
            ps.advance(&self.dabs.dabs, &self.prm);
        }
    }

    /// The paths the stroke changed (in document order) and what it made of them.
    fn results(&self) -> Vec<(NodeId, Reshaped)> {
        let tail = self.dabs.tail();
        let mut out: Vec<(usize, NodeId, Reshaped)> =
            self.paths.iter().filter_map(|(i, ps)| Some((*i, self.targets.paths.get(*i)?.0, ps.finish(&self.dabs.dabs, tail, &self.prm)?))).collect();
        out.sort_by_key(|(i, ..)| *i);
        out.into_iter().map(|(_, id, r)| (id, r)).collect()
    }

    /// The objects under the brush left as they are, and the status message about them.
    fn skipped(&self) -> (Vec<u64>, Option<String>) {
        let mut ids = vec![];
        let mut kinds: Vec<&str> = vec![];
        for (id, _, what) in self.skipped.iter().filter_map(|i| self.targets.blocked.get(*i)) {
            ids.push(id.0);
            if !kinds.contains(what) {
                kinds.push(what);
            }
        }
        let msg = (!ids.is_empty()).then(|| {
            let n = ids.len();
            let (tool, kinds) = (self.prm.kind.label(), kinds.join(", "));
            if n == 1 {
                format!("{tool} left {n} object under the brush as it was ({kinds}): it reshapes paths only")
            } else {
                format!("{tool} left {n} objects under the brush as they were ({kinds}): it reshapes paths only")
            }
        });
        (ids, msg)
    }
}

/// The number keys of `object.liquify`. [`LiquifyParams::from_json`] reads a value that is not a
/// number as the key left out.
const LIQUIFY_NUMBERS: &[&str] =
    &["diameter", "width", "height", "angle", "intensity", "detail", "simplify", "rate", "complexity", "horizontal", "vertical"];

fn liquify(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.liquify";
    check_numbers(p, LIQUIFY_NUMBERS, C)?;
    let prm = LiquifyParams::from_json(p).ok_or_else(|| bad(C, "missing or unknown `tool`"))?;
    // `LiquifyParams::from_json` uses a key's default for a value that is not true or false.
    check_switches(p, &["usePressure", "simplifyOn", "affectAnchors", "affectIn", "affectOut"], C)?;
    let pts = samples_of(p, "points").filter(|v| !v.is_empty()).ok_or_else(|| bad(C, "points must be a non-empty [[x,y,pressure?]…] list"))?;
    if pts.iter().any(|(q, f)| !q.x.is_finite() || !q.y.is_finite() || !f.is_finite()) {
        return Err(bad(C, "points must be finite"));
    }
    let roots = match named_ids(p)? {
        Some(v) => v,
        None => {
            let st = s.doc()?;
            let selected: Vec<NodeId> =
                st.selection.objects.iter().copied().filter(|id| vectorcraft_tools::in_isolation(&st.doc, st.isolation, *id)).collect();
            // With nothing selected in isolation mode, every path in the isolated object.
            if selected.is_empty() { st.isolation.into_iter().collect() } else { selected }
        }
    };
    let base = s.doc()?.doc.clone();
    let mut key = p.clone();
    if let Some(o) = key.as_object_mut() {
        o.remove("points");
        o.insert("__roots".into(), json!(roots.iter().map(|r| r.0).collect::<Vec<_>>()));
    }
    // A live drag: the same stroke as the last preview with more samples goes on from there.
    let mut stroke = match s.liquify_stroke.take() {
        Some(st) if Arc::ptr_eq(&st.base, &base) && st.key == key && pts.starts_with(st.dabs.samples()) => st,
        _ => Box::new(LiquifyStroke::new(base, key, prm, &roots)),
    };
    let done = stroke.dabs.samples().len();
    stroke.extend(pts.get(done..).unwrap_or_default());
    let results = stroke.results();
    let (skipped, warning) = stroke.skipped();
    // When the stroke reshapes no path, the document and its undo history stay as they are.
    let changed = if results.is_empty() {
        vec![]
    } else {
        s.edit(&format!("{} Tool", prm.kind.label()), |d, sel| {
            let mut changed = vec![];
            for (id, new) in results {
                let Some(n) = d.node_mut(id) else { continue };
                if let NodeKind::Path { path, live, .. } = &mut n.kind {
                    sel.renumber_anchors(id, &new.to, &new.path);
                    *path = new.path;
                    *live = None;
                    changed.push(id.0);
                }
            }
            Ok(changed)
        })?
    };
    if s.in_interaction() {
        s.liquify_stroke = Some(stroke);
    }
    let mut out = json!({ "ids": changed, "skipped": skipped });
    if let Some(w) = warning {
        out["warning"] = json!(w);
    }
    Ok(out)
}

// ---------- puppet warp ----------

/// The objects a Puppet Warp command works on: `id`/`ids`, each once in the order first listed, else
/// `default`.
fn puppet_ids(p: &Value, default: impl FnOnce() -> Result<Vec<NodeId>>) -> Result<Vec<NodeId>> {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<NodeId> = match named_ids(p)? {
        Some(v) => v.into_iter().filter(|id| seen.insert(*id)).collect(),
        None => default()?,
    };
    if ids.is_empty() {
        return Err(EngineError::Other("select the artwork to warp".into()));
    }
    Ok(ids)
}

fn puppet_warp(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.puppetWarp";
    let expand = expand_param(p, C)?;
    let pins = points_of(p, "pins").ok_or_else(|| bad(C, "pins must be [[x,y]…]"))?;
    let moved = points_of(p, "moved").ok_or_else(|| bad(C, "moved must be [[x,y]…]"))?;
    let rest = switch_or(p, "rest", false, C)?;
    if (pins.is_empty() && !rest) || pins.len() != moved.len() {
        return Err(bad(C, "pins and moved must be non-empty lists of the same length"));
    }
    if pins.iter().chain(&moved).any(|q| !q.x.is_finite() || !q.y.is_finite()) {
        return Err(bad(C, "pins must be finite"));
    }
    // While an object of a dynamic symbol instance's art is selected, the selection is refused, as
    // `selected_roots` refuses it.
    let selected = || {
        refuse_symbol_part(s)?;
        Ok(s.doc()?.selection.objects.clone())
    };
    let ids = if rest { puppet_ids(p, selected)? } else { outermost(&s.doc()?.doc, puppet_ids(p, || selected_roots(s))?) };
    let angles: Vec<Option<f64>> = match p.get("angles") {
        None | Some(Value::Null) => vec![None; pins.len()],
        Some(Value::Array(a)) if a.len() == pins.len() && a.iter().all(|v| v.is_null() || v.is_number()) => {
            a.iter().map(|v| v.as_f64().filter(|d| d.is_finite()).map(f64::to_radians)).collect()
        }
        Some(_) => return Err(bad(C, "angles must be a list as long as pins (degrees or null)")),
    };
    let ids_json = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() });
    if rest {
        let pins: Vec<PuppetPin> = pins.iter().zip(&moved).zip(angles).map(|((r, a), angle)| PuppetPin { rest: *r, at: *a, angle }).collect();
        // When the art and its pins come out as they were, the document and its undo history stay
        // as they are.
        let before = s.doc()?.doc.clone();
        super::overprint::edit_counted(s, "Puppet Warp", |d| {
            warp_from_rest(d, &ids, pins, expand).map_err(|e| bad(C, e))?;
            let same = match (&d.puppet, &before.puppet) {
                (Some(now), Some(then)) => now.same_warp(then),
                (now, then) => now.is_none() && then.is_none(),
            };
            Ok(usize::from(!same || ids.iter().any(|id| d.node(*id) != before.node(*id))))
        })?;
        return Ok(ids_json);
    }
    let mesh = mesh_for(&s.doc()?.doc, &ids, expand).ok_or_else(|| EngineError::Other("nothing to warp".into()))?;
    // A step saved by an earlier version can have a pin off the mesh and plays as it did.
    if !s.replaying() {
        check_pins_on(&mesh, pins.iter().copied()).map_err(|e| bad(C, e))?;
    }
    // When every pin stays where it is and turns the art by 0° or is free, the document and its undo
    // history stay as they are.
    if pins == moved && angles.iter().all(|a| a.is_none_or(|a| a == 0.0)) {
        return Ok(ids_json);
    }
    let pins: Vec<arap::Pin> = pins.iter().zip(&moved).zip(angles).map(|((a, b), angle)| arap::Pin { angle, ..arap::Pin::new(*a, *b) }).collect();
    let deformed = arap::deform(&mesh, &pins);
    let f = |q: Point| mesh.map(&deformed, q);
    let doc = s.doc()?.doc.clone();
    let symbols = doc.symbol_boxes();
    s.edit("Puppet Warp", |d, _| {
        let placements = d.corner_placements(ids.iter().copied());
        for id in &ids {
            let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            if let Some(&placement) = placements.get(id) {
                start_warp_corner_axes(n, placement, None);
            }
            warp_node_with(n, &f, &symbols);
        }
        Ok(())
    })?;
    Ok(ids_json)
}

/// Forget the Puppet Warp pins: not an undo step, and a saved document stays saved (pins are
/// never saved, [`crate::DocState::change_unsaved`]).
pub(crate) fn drop_puppet_pins(st: &mut crate::DocState) {
    st.change_unsaved(|d| Arc::make_mut(d).puppet = None);
}

/// `expand` of the Puppet Warp commands: how far the mesh reaches past the art, 0 to 1000 pt (3 by default).
fn expand_param(p: &Value, cmd: &str) -> Result<f64> {
    number_in(p, "expand", 3.0, (0.0, 1000.0), cmd)
}

fn puppet_pins(s: &mut Session, p: &Value) -> Result<Value> {
    let expand = expand_param(p, "object.puppetWarp.pins")?;
    let ids = puppet_ids(p, || Ok(s.doc()?.selection.objects.clone()))?;
    let set = PinSet::of(&s.doc()?.doc, &ids, expand).ok_or_else(|| EngineError::Other("nothing to warp".into()))?;
    let mut v = set.params(&set.pins, expand);
    v["auto"] = json!(set.auto);
    if set.left_out > 0 {
        v["leftOut"] = json!(set.left_out);
    }
    Ok(v)
}
