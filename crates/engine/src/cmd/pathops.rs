//! Pathfinder panel (`object.pathfinder.*`) and Object → Path commands backed by
//! `craft-pathops`: Offset Path, Outline Stroke, Simplify, Add Anchor Points, Split Into Grid,
//! Clean Up and Divide Objects Below.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use craft_geom::{Affine, BezPath, FillRule, Line, PathData, Rect, Shape as _, SubPath};
use craft_pathops as po;
use craft_pathops::{BoolOp, PathfinderOp};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, GradientKind, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::path_outline::{self, subpath_control_bounds as unite_control_bounds};
use vectorcraft_doc::{
    AnchorRef, Appearance, Document, Effect, Knockout, LockedArtboards, Node, NodeId, NodeKind, OpacityMask, SegmentRef, TextObject,
};
use vectorcraft_flatten::gradient_inks::{note_inks, noting_inks};
#[cfg(test)]
pub(crate) use vectorcraft_flatten::outline::OUTLINE_TOO_COMPLEX;
pub(super) use vectorcraft_flatten::outline::try_outline_strokes_with_retry;
pub(crate) use vectorcraft_flatten::outline::{
    Style, assemble, compound_shape_path, drop_copied_attributes, leaves, node_path, outlinable, outlined_stroke, replace_leaves, replace_objects,
    separate, shape_node, stand_in_once, stroked_objects, styled_copy, text_outline, try_outline_compound_shape, try_outline_strokes,
    with_transparency,
};
use vectorcraft_flatten::own_paint::{PaintScope, before_leaving};
use vectorcraft_render::effects::open_operands::{close_filled, fills_nothing, subpath_without_area};
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes};
use vectorcraft_render::effects::{
    ShownGradients, SymbolArtBudget, close_gaps, close_shape_gaps, joining_precision, keeps_fit, note_incomplete_effect, offset_filled, piece_look,
};

use super::edit::{selected_roots, selected_roots_for_pathfinder, selection_roots};
use super::expand::{LEFT_AS_THEY_ARE, report_left_because};
use super::faces::KeptFaces;
use super::oncanvas::holding;
use super::textwrap_results::{append_warning, note_dropped, warn_dropped, with_dropped};
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, check_switches, checked_ids_or_selection, cmd, has_doc, has_selected_path, has_selection,
    number_in, switch_or, text_param,
};

mod operands;
mod trap;

#[cfg(test)]
pub(crate) use operands::shape_count;
use operands::{Graphics, Operands};
pub use operands::{OperandTaker, operand_count};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.pathfinder.unite",
            "Unite",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim or a selected object is or holds a line or another open path that encloses no area once closed, and so does not change the result's shape (when such a path leaves the result empty, as in Intersect, the error says so), or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Unite)
        ),
        cmd!(
            "object.pathfinder.minusFront",
            "Minus Front",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim or a selected object is or holds a line or another open path that encloses no area once closed, and so does not change the result's shape (when such a path leaves the result empty, as in Intersect, the error says so), or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::MinusFront)
        ),
        cmd!(
            "object.pathfinder.intersect",
            "Intersect",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim or a selected object is or holds a line or another open path that encloses no area once closed, and so does not change the result's shape (when such a path leaves the result empty, as in Intersect, the error says so), or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Intersect)
        ),
        cmd!(
            "object.pathfinder.exclude",
            "Exclude",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim or a selected object is or holds a line or another open path that encloses no area once closed, and so does not change the result's shape (when such a path leaves the result empty, as in Intersect, the error says so), or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Exclude)
        ),
        cmd!(
            "object.pathfinder.divide",
            "Divide",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is). When open paths are among them, the command stops with an error and leaves the art unchanged if the paths are too many or too complex to map. This happens when the paths it maps, as it prepares them from the selection, have more than 65,536 segments, have more than 131,072 pieces once cut where they meet, or exceed the sweep's work budget, which counts pairs of segments with overlapping bounds. → {ids, warning?: a stroke outline was too complex to trim, art with open paths was too complex to cut by the areas where members of an expanded Intertwine are raised, so these may not be in front, or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}; a piece shows a gradient at the place it has on the whole shape",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Divide)
        ),
        cmd!(
            "object.pathfinder.trim",
            "Trim",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim, or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}; a piece shows a gradient at the place it has on the whole shape",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Trim)
        ),
        cmd!(
            "object.pathfinder.merge",
            "Merge",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim, or the result lost text wrap options because wrapping text around it would take too much work, or the shapes are too complex to keep their gradients in place, warningDetails?: with lost options, the same warnings as separate strings}; a piece shows a gradient at the place it has on the whole shape, or across the shapes that Merge joins in it",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Merge)
        ),
        cmd!(
            "object.pathfinder.crop",
            "Crop",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim, or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}; a piece shows a gradient at the place it has on the whole shape",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Crop)
        ),
        cmd!(
            "object.pathfinder.outline",
            "Outline",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim, or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}; an edge shows a gradient at the place it has on the whole shape",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::Outline)
        ),
        cmd!(
            "object.pathfinder.minusBack",
            "Minus Back",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), precision?: pt 0.001..10, removeRedundantPoints?: bool, removeUnpainted?: bool (default: the Pathfinder Options, see object.pathfinder.options; the values used join the journal entry), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} operate on the selected objects (back → front; a group, layer or compound shape with a live Pathfinder effect or a geometry effect such as a warp takes part as the shapes its effects leave; hidden objects take no part: a hidden member goes with the group it is in, and a selected object that is hidden or shows nothing because all its members are hidden stays as it is) → {ids, warning?: a stroke outline was too complex to trim or a selected object is or holds a line or another open path that encloses no area once closed, and so does not change the result's shape (when such a path leaves the result empty, as in Intersect, the error says so), or the result lost text wrap options because wrapping text around it would take too much work, warningDetails?: with lost options, the same warnings as separate strings}",
            has_selection,
            |s, p| run_pf(s, p, PathfinderOp::MinusBack)
        ),
        cmd!(
            "object.pathfinder.trap",
            "Trap…",
            ["Window", "Pathfinder"],
            None,
            "{ids?: [id…] (selected first; default: the selection), thickness?: pt 0.01..5000 (0.25; how far the lighter colour reaches into the darker one across vertical edges), heightWidth?: % 1..1000 (100; the reach across horizontal edges as a percentage of the vertical one), tintReduction?: % 0..100 (40; the trap paints the lighter colour at this percentage of its tint), trapsWithProcessColor?: bool (false; a swatch (spot) colour's trap is painted with its CMYK process equivalent), reverseTraps?: bool (false; the darker colour spreads into the lighter one, except a rich black), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} adds overprinting traps where the selected objects' visible areas of different fills meet (solid colours, gradients, which count as their average color along the shared edge, and patterns, which without reverseTraps spread into the color or gradient next to them; not freeform or contour gradients; a compound shape as its area; a group, layer or compound shape with a live Pathfinder effect as the shapes the effect leaves; a clip group's members as its clipping path shows them), each at the opacity of the shape whose fill it spreads, grouped directly above the topmost selected object and selected; traps between members of a group or layer that clips, or that has opacity, a blend mode, an opacity mask, isolated blending, raster effects or a Transform effect, go in one group inside it, above the topmost selected art there; the objects stay as they are → {ids: the new groups, warning?: a stroke outline was too complex to trim}",
            has_selection,
            trap
        ),
        cmd!(
            "object.pathfinder.options",
            "Pathfinder Options…",
            ["Window", "Pathfinder"],
            None,
            "{precision?: pt 0.001..10 (0.01; how closely the Pathfinder operations follow the paths: results are refit to within it and pieces thinner than it are dropped; Unite, Exclude and Merge join edges with a gap of at most it, and at most 10 µm, between them; Outline treats crossings closer together than precision / 10000 as one point, or than the tolerance for the art's size when that is larger), removeRedundantPoints?: bool (false; the results lose the anchors that don't change their shape), removeUnpainted?: bool (false; Divide and Outline leave out the pieces of objects with no fill)} Pathfinder Options, kept in the preferences and used by every later Shape Mode and Pathfinder operation (not Trap); {} reads them → the options",
            always,
            pathfinder_options
        ),
        cmd!(
            "object.path.outlineStroke",
            "Outline Stroke",
            ["Object", "Path"],
            None,
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} replace stroked paths with filled outlines (a compound shape with a stroke becomes the path of its area and the outline of that stroke); a dimension whose lines are outlined becomes a plain group of its art, except one selected with art it measures, directly or in groups without fills, strokes or effects of their own: its lines stay as they are, and if the outlined art no longer fits its link it stays where it was, no longer linked; fails if any stroke is too complex to outline, or if a geometry effect on a path with strokes can't be applied in full (too complex, or its plug-in fails, is missing or is turned off). The own fills and strokes of a group or layer around a stroked path become paths among its members, so they do not paint the outline, and in a selected group these paths are outlined too; where they can't (such as under an effect that reshapes the members), the path keeps its strokes, and the command fails when nothing else is outlined. So does a path in an object with a 3D effect whose faces would change: one with more fills or strokes under an effect that builds solids, one with a brushed stroke or a stroke with geometry effects of its own, and any path under Revolve. Under a selected compound shape the members keep their strokes: the compound shape does not draw them, and outlines would change its area. A member selected on its own is outlined, and its outline then counts for the area → {ids, leftLive?: [the paths that keep their strokes for that], warning?: a stroke outline was too complex to trim, paths kept their strokes for the paint of a group or the faces of a 3D effect around them, or an outline lost text wrap options because wrapping text around it would take too much work, joined by \"; \", warningDetails?: with paths left or lost options, the same warnings as separate strings}",
            has_selection,
            outline_stroke
        ),
        cmd!(
            "object.path.offsetPath",
            "Offset Path…",
            ["Object", "Path"],
            None,
            "{offset: pt (negative insets), joins?: \"miter\"|\"round\"|\"bevel\", miterLimit?: 1..500 (4)} → {ids} (new objects above the originals: a path for a path, and for a group a group of its paths' offsets, without its clipping paths and hidden and locked members, and without what an inset leaves nothing of; in a selected group that clips, or has opacity, a blend mode, an opacity mask, isolated blending, knockout, fills, strokes or effects, or that holds such a group, each offset goes inside the group, above its original; live or generated art, such as a compound shape or a graph, and a group that is a clipping path or, unless it is a clip group, has a Pathfinder effect get a group of offsets above them with their opacity, blending, knockout and opacity mask, locked members included)",
            can_offset_path,
            offset_path
        ),
        cmd!(
            "object.path.simplify",
            "Simplify…",
            ["Object", "Path"],
            None,
            "{tolerance?: pt (1), level?: 0..100 (the Simplify slider, in place of tolerance: 0 fewest anchor points, 50 is 1 pt, every 10 levels halves or doubles it), auto?: bool (Auto-Simplify: the lowest level whose tolerance is at most 1/400 of the selection's longer side, or 100 when that side is under 12.5 pt), cornerAngle?: deg 0..180 (30), straightLines?: bool, wholePaths?: bool (false: a path with segments direct-selected, or between direct-selected anchors, simplifies only each run of them between its end anchors, which stay as they are, and keeps the runs selected; true simplifies those paths whole)} → {ids, before, after} anchor counts, and the level used with level or auto",
            has_selected_path,
            simplify
        ),
        cmd!(
            "object.path.smooth",
            "Smooth…",
            ["Object", "Path"],
            None,
            "{level?: 0..100 (50; the Smooth slider: 0 leaves paths untouched, 100 maximum smoothing; each path is smoothed progressively along its length so jags and kinks go first, then bumps and corners, and at high levels open curves relax toward a gentle arc while closed shapes round toward their best-fit ellipse), auto?: bool (Auto-Smooth: picks an adaptive level from 15 to 65 based on each targeted path's irregularity), ids?: [id…] (default: the selection)} smooth each path under the objects, compound path members included, as one undo step; without ids, a path with multiple adjacent anchor points or segments direct-selected smooths only the sections between them, which stay selected, while a path with only a single anchor or no segment selected is smoothed whole → {ids, before, after} anchor counts, and the level used",
            has_selected_path,
            smooth
        ),
        cmd!("object.path.addAnchorPoints", "Add Anchor Points", ["Object", "Path"], None, "{} → {ids}", has_selected_path, add_anchor_points),
        cmd!(
            "object.path.divideObjectsBelow",
            "Divide Objects Below",
            ["Object", "Path"],
            None,
            "{} cut the objects below with the selected path, which is removed, or stays with an error when it cuts none; an open path cuts along the line that is drawn, without closing it; a key of a blend stays one path, with the pieces as its subpaths; a piece shows a gradient at the place it has on the whole object → {ids, warning?: an object could not be cut}",
            has_selected_path,
            divide_objects_below
        ),
        cmd!(
            "object.path.splitIntoGrid",
            "Split Into Grid…",
            ["Object", "Path"],
            None,
            "{rows?: 2, columns?: 2, gutter?: pt (12), rowGutter?, columnGutter?: pt (one of the two; `gutter` when left out), totalHeight?, totalWidth?: pt (the grid's size; the selected paths' when left out), height?, width?: pt (each row's and column's size, which then sets the total), addGuides?: false (ruler guides along the row and column edges)} one grid of rectangles over the selected paths replaces them, painted as the topmost one → {ids, guides: count}",
            has_selected_path,
            split_into_grid
        ),
        cmd!(
            "object.path.cleanUp",
            "Clean Up…",
            ["Object", "Path"],
            None,
            "{strayPoints?: true, unpaintedObjects?: true, emptyTextPaths?: true, hairlineSlivers?: false (closed paths and compound paths outside template layers with a visible fill, no visible stroke and no effect, whose fill no circle `sliverWidth` across fits inside; a compound path counts as one object, and guides, the clipping paths of groups and layers, objects at 0% opacity and their members, and the members of live and generated art stay), sliverWidth?: pt 0.001..3 (0.03 mm, VectorCraft's own default)} remove them from the visible, unlocked objects (not those on a locked artboard), as one undo step, except the clipping paths of groups and layers and what a group or compound path used as one holds → {removed, warning?: how many shapes hairlineSlivers could not measure (too complex, or past the run's limit of work) and left as they are}",
            has_doc,
            clean_up
        ),
    ]
}

// ---------- helpers ----------

/// Number param that also accepts a string when all of it is a number (`"10"`, not `"10abc"`).
pub(crate) fn num_param(p: &Value, key: &str) -> Option<f64> {
    match p.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => whole_number(s),
        _ => None,
    }
    .filter(|v: &f64| v.is_finite())
}

/// A distance param in points: a number, or a string with a unit (`"5 mm"`; bare numbers are
/// points).
pub(crate) fn len_param(p: &Value, key: &str) -> Option<f64> {
    match p.get(key)? {
        Value::String(s) => vectorcraft_doc::Unit::Points.parse(s).filter(|v| v.is_finite()).or_else(|| num_param(p, key)),
        _ => num_param(p, key),
    }
}

/// The number `p` gives `cmd` for `key`, or `None` when `p` leaves it out. A string counts only when
/// all of it is a number (`"20"`). Any other value, such as null, `true`, `"wide"` or `"20abc"`, is
/// an error: "`{key}` must be a number, not {v}".
pub(crate) fn number_given(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    match super::given(p, key) {
        None => Ok(None),
        Some(v) => match v {
            Value::String(s) => whole_number(s),
            _ => num_param(p, key),
        }
        .map(Some)
        .ok_or_else(|| bad(cmd, format!("`{key}` must be a number, not {v}"))),
    }
}

/// The number `p` gives `cmd` for `key`, as [`number_given`] reads it, or `default` when `p` leaves it
/// out. A number outside `range` is an error ([`super::in_range`]). While a saved step plays, the
/// nearest end is used.
pub(crate) fn number_given_in(p: &Value, key: &str, default: f64, range: (f64, f64), cmd: &str) -> Result<f64> {
    number_given(p, key, cmd)?.map_or(Ok(default), |n| super::in_range(n, key, range, cmd))
}

/// The miter limits a stroke or an offset takes.
pub(crate) const MITER_LIMITS: (f64, f64) = (1.0, 500.0);

/// The distance `p` gives `cmd` for `key`, or `None` when `p` leaves it out. A string counts only
/// when all of it is a length that [`vectorcraft_doc::Unit::parse`] reads (`"5 mm"`) or a number. Any
/// other value, such as null or `"20abc"`, is an error, as [`number_given`] gives it.
pub(crate) fn length_given(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    match super::given(p, key) {
        None => Ok(None),
        Some(v) => match v {
            Value::String(s) => vectorcraft_doc::Unit::Points.parse(s).filter(|v| v.is_finite()).or_else(|| whole_number(s)),
            _ => num_param(p, key),
        }
        .map(Some)
        .ok_or_else(|| bad(cmd, format!("`{key}` must be a number, not {v}"))),
    }
}

/// `s` as a finite number when all of it, spaces around it aside, is one.
fn whole_number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// The Shape Mode commands' warning, which the status bar shows, when a selected object is or holds
/// a line or another open path that encloses no area once closed, and so does not change the result's
/// shape (the result still takes its paint from the frontmost object, as without the warning).
pub const SHAPE_MODE_OPEN_PATH_NO_AREA: &str = "a line or other open path that encloses no area does not change the result's shape; to include it, apply Object › Path › Outline Stroke to it first";

/// `path` has an open subpath that encloses no area once closed (a straight line, or an evenodd
/// contour traced twice), by the area its fill rule gives, so a self-crossing path whose signed
/// area is zero (a bow tie) still counts as enclosing area, as Divide measures it.
fn has_open_subpath_without_area(path: &PathData, rule: FillRule) -> bool {
    path.subpaths.iter().any(|sp| !sp.closed && subpath_without_area(sp, rule))
}

/// The paint of `n` in the document: that of its first character for type, or the type's own fills and strokes
/// when that character has none. A gradient without a place has none here either, and fits what it paints.
pub(crate) fn style_of(n: &Node) -> Style {
    if let NodeKind::Text(t) = &n.kind { type_style(n, t, None) } else { Style::of(n) }
}

/// [`style_of`] with every gradient fixed to its place on `n`.
fn placed_style_of(d: &Document, n: &Node) -> Style {
    if let NodeKind::Text(t) = &n.kind {
        return type_style(n, t, Some(d));
    }
    let style = Style::of(n);
    match ShownGradients::of(Some(d), n) {
        Some(shown) => Style { appearance: shown.placed, ..style },
        None => style,
    }
}

/// [`style_of`] for type `n`. With a document, fitted character gradients use the resolved layout bounds,
/// and fitted gradients of the type object's own fills and strokes use its geometric bounds.
fn type_style(n: &Node, t: &TextObject, doc: Option<&Document>) -> Style {
    let paints = |a: &Appearance| a.items.iter().any(|i| i.visible() && !i.paint().is_none());
    let mut appearance = t.first_style().appearance();
    if !paints(&appearance) && paints(&n.appearance) {
        appearance.items = n.appearance.items.clone();
        if doc.is_some()
            && let Some(bounds) = n.geometric_bounds()
        {
            appearance.pin_gradients(bounds);
        }
    } else {
        if let Some(d) = doc
            && appearance.has_unplaced_gradient()
        {
            let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &d.inline_resolved(t)).bounds;
            appearance.pin_gradients(bounds);
        }
        // The characters have the places of their gradients and patterns in the space of the type.
        appearance.transform_gradients(t.xf);
        for item in &mut appearance.items {
            if let Paint::Pattern { xf, .. } = item.paint_mut() {
                *xf = vectorcraft_doc::pattern::moved_placement(t.xf, *xf);
            }
        }
    }
    Style { appearance, opacity: n.opacity, blend: n.blend }
}

/// The members of `n`, a group or layer, that it draws: all but the original shapes a Shaper group
/// keeps as its first member. None for other objects.
fn members(n: &Node) -> &[Arc<Node>] {
    let sources = usize::from(n.extras().shaper.is_some() && !n.clips());
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.get(sources..).unwrap_or_default(),
        _ => &[],
    }
}

/// [`members`] without the clipping path of a clip group or layer, which only clips the others.
fn unclipping_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> + Clone {
    let clip = n.clipping_path().map(Arc::as_ptr);
    members(n).iter().filter(move |c| Some(Arc::as_ptr(c)) != clip)
}

/// The [`members`] of `n` that take part in Pathfinder operations: all but the marked copies of
/// raised members ([`vectorcraft_doc::NodeExtras::raised_copy`]), whose shapes the members themselves
/// add.
pub(crate) fn shape_members(n: &Node) -> impl DoubleEndedIterator<Item = &Arc<Node>> {
    members(n).iter().filter(|c| !c.extras().raised_copy)
}

/// [`shape_members`] without the clipping path of a clip group or layer ([`unclipping_members`]).
fn unclipping_shapes(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    unclipping_members(n).filter(|c| !c.extras().raised_copy)
}

/// Does `n` draw nothing because it is hidden, or because every member of its group or layer does so?
fn all_hidden(n: &Node) -> bool {
    let mut shown = unclipping_members(n);
    !n.visible || shown.clone().next().is_some() && shown.all(|c| all_hidden(c))
}

/// Does `n` give a Pathfinder operation nothing because everything in it is hidden? The clipping path
/// of a clipping layer is still an operand of a Pathfinder effect there when the other members are hidden.
fn gives_nothing_hidden(d: &Document, n: &Node) -> bool {
    if !all_hidden(n) {
        return false;
    }
    let mut lv = vec![];
    shown_pf_leaves(d, n, &mut lv);
    // A compound shape whose members are all hidden is a path without points.
    !lv.iter().any(has_points) && !effect_leaves_nothing(d, n)
}

/// Leave out of `roots`, the selected objects, those that stay in the document because they are hidden,
/// lie in a hidden group or layer, or hold only hidden art ([`gives_nothing_hidden`]).
fn leave_out_hidden(d: &Document, roots: &mut Vec<NodeId>) {
    let places = d.index_paths(roots.iter().copied());
    roots.retain(|id| places.get(id).is_none_or(|place| takes_part(d, place)));
}

/// Does the object at `place` take part in an operation, in groups and layers that are all visible?
fn takes_part(d: &Document, place: &[usize]) -> bool {
    let mut around = (1..place.len()).filter_map(|depth| d.node_at(place.get(..depth)?));
    around.all(|n| n.visible) && d.node_at(place).is_none_or(|n| !gives_nothing_hidden(d, n))
}

/// Does `leaf`, a leaf shape, have an anchor? Type counts as a shape whatever its characters are.
pub(crate) fn has_points(leaf: &Node) -> bool {
    match &leaf.kind {
        NodeKind::Path { path, .. } => !path.is_empty(),
        NodeKind::Compound { children, .. } => children.iter().any(|c| has_points(c)),
        NodeKind::Text(_) => true,
        _ => false,
    }
}

/// `n`, a group, layer or compound shape with visible geometry effects of its own (a warp, an Offset
/// Path or the copies of a Transform), as the art the canvas draws for it, without those effects and
/// within the limits of the live ones ([`vectorcraft_render::effects::shape_art`]). Its Pathfinder
/// effects run first ([`operated_leaves`]), then the effects of its members and its own. A clip group
/// stays one, with its clipping path reshaped too, and so does the marked copy of a raised member. The
/// letters of each type object inside it are one path, and `graphics` says how its inline graphics take
/// part. A path without points in the art stands for a shape that the effects leave nothing of. The symbol
/// art of `n` and of the reshaped groups inside it is counted in `budget`. `None` for an object without
/// such effects.
fn reshaped_art(d: &Document, n: &Node, graphics: Graphics, budget: &SymbolArtBudget) -> Option<Node> {
    let mut art = reshaped_group(d, n, graphics, budget)?;
    finish_reshaped(&mut art);
    Some(art)
}

/// The parameter that marks a geometry effect of a fill or stroke that [`set_rows_aside`] hides. The
/// shapes of a group are reshaped without those effects, which would make a shape of each fill and
/// stroke, and keep them for what the operation leaves, as in a group without effects. A Transform with
/// Scale Strokes & Effects scales them while they are hidden.
static ASIDE: LazyLock<String> = LazyLock::new(aside_mark);

/// The name of [`ASIDE`]. It has a random part, so an effect of the document, of a symbol or of a plug-in
/// does not have the mark.
fn aside_mark() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    format!("_aside{:016x}", RandomState::new().build_hasher().finish())
}

/// The id of the hidden effect by which [`mark_fitted`] marks a fill or stroke. It has the random part of
/// [`ASIDE`].
static FITTED: LazyLock<String> = LazyLock::new(|| format!("_fitted{}", *ASIDE));

/// Marks the fills and strokes of the letter outlines in `m` whose gradients fit the text in `style`. Each mark
/// holds the fitted gradient and its placement before the geometry effects.
fn mark_fitted(m: &mut Node, style: &Style) {
    let fits = |i: &AppearanceItem| matches!(i.paint(), Paint::Gradient(g) if !g.is_placed());
    for (item, own) in m.appearance.items.iter_mut().zip(&style.appearance.items) {
        if fits(own) && matches!(item.paint(), Paint::Gradient(g) if g.is_placed()) {
            let params = json!({"paint": own.paint(), "placed": item.paint()});
            item.effects_mut().push(Effect { id: FITTED.clone(), params, visible: false });
        }
    }
}

/// Restores a marked gradient's fitted style when its placement has only moved or scaled uniformly. Explicit
/// freeform points keep their evaluated positions. Returns the appearance with the evaluated placements, or
/// `None` if there are no marks.
fn take_fitted(style: &mut Style) -> Option<Appearance> {
    let mark = |i: &AppearanceItem| i.effects().iter().position(|e| e.id == *FITTED);
    if !style.appearance.items.iter().any(|i| mark(i).is_some()) {
        return None;
    }
    let mut placed = style.appearance.clone();
    for (item, shown) in style.appearance.items.iter_mut().zip(&mut placed.items) {
        let Some(at) = mark(item) else { continue };
        shown.effects_mut().remove(at);
        let mut held = item.effects_mut().remove(at);
        let Ok(Paint::Gradient(before)) = serde_json::from_value(held.params["placed"].take()) else { continue };
        let Paint::Gradient(evaluated) = item.paint() else { continue };
        if !keeps_fit(&before, evaluated) {
            continue;
        }
        let Ok(Paint::Gradient(mut fitted)) = serde_json::from_value(held.params["paint"].take()) else { continue };
        if fitted.gradient.kind == GradientKind::Freeform && fitted.has_freeform_points() {
            fitted.freeform.clone_from(&evaluated.freeform);
        }
        *item.paint_mut() = Paint::Gradient(fitted);
    }
    Some(placed)
}

/// [`reshaped_art`] before the effects of the fills and strokes that are set aside show again.
fn reshaped_group(d: &Document, n: &Node, graphics: Graphics, budget: &SymbolArtBudget) -> Option<Node> {
    use vectorcraft_render::effects;
    if !n.visible || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || !effects::has_geometry(&n.appearance.effects) {
        return None;
    }
    if n.is_compound_shape() && !compound_shows(d, n) {
        return Some(Node::group(n.id, vec![]));
    }
    let source = group_operands(d, n, graphics, budget);
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    let mut art = effects::shape_art_with_raised_copies(Some(d), &source, Some(&hook), budget)?;
    if source.is_compound_shape()
        && !art.is_compound_shape()
        && let Some(children) = art.children_mut()
    {
        // The pieces a plug-in paints are drawn inside the opacity and blend mode of the shape.
        for c in children {
            let c = Arc::make_mut(c);
            Style::of(c).within(n).apply(c);
        }
        (art.opacity, art.blend) = (1.0, BlendMode::Normal);
    }
    art.appearance.effects.retain(|e| !effects::is_geometry(&e.id));
    if !shows_leaf(&art) && shows_shape_in(d, n, graphics.includes_inline()) {
        art.children_mut()?.push(Arc::new(left_empty(n.id)));
    }
    Some(art)
}

/// Group or layer `n` as its geometry effects take it: the shapes its Pathfinder effects leave, or its
/// members as [`member_operand`] gives them. A compound shape without a Pathfinder effect stays as it is.
fn group_operands(d: &Document, n: &Node, graphics: Graphics, budget: &SymbolArtBudget) -> Node {
    use vectorcraft_render::effects;
    let mut m = n.clone();
    if let Some(mut pieces) = operated_leaves(d, n) {
        if pieces.is_empty() && shows_shape(d, n) {
            pieces.push(left_empty(n.id));
        }
        pieces.iter_mut().for_each(set_rows_aside);
        m.kind = NodeKind::Group { children: pieces.into_iter().map(Arc::new).collect(), clip: false };
        m.extras_mut().shaper = None;
        if n.is_compound_shape() {
            // The pieces have the paint and transparency of the compound shape already.
            m.extras_mut().compound_shape = false;
            (m.opacity, m.blend) = (1.0, BlendMode::Normal);
        }
    } else if n.is_compound_shape() {
        set_rows_aside(&mut m);
        return m;
    } else {
        let clip_at = n.clipping_path_index();
        let operand =
            |(i, c): (usize, &Arc<Node>)| if clip_at == Some(i) { Some(clipping_operand(c)) } else { member_operand(d, c, graphics, budget) };
        let shown: Vec<Arc<Node>> = members(n).iter().enumerate().filter_map(operand).map(Arc::new).collect();
        if !n.clips() && n.extras().shaper.is_some() {
            m.extras_mut().shaper = None;
        }
        if let Some(children) = m.children_mut() {
            *children = shown;
        }
    }
    m.appearance.effects.retain(|e| !effects::is_pathfinder(&e.id));
    m
}

/// Member `n` of a group as the geometry effects of the group take it: type as [`type_member`] gives
/// it, and a group with effects of its own as what those leave. `None` for a path without anchors,
/// type that gives no operand, or a compound shape that shows no shape.
fn member_operand(d: &Document, n: &Node, graphics: Graphics, budget: &SymbolArtBudget) -> Option<Node> {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            let mut m = n.clone();
            set_rows_aside(&mut m);
            has_points(n).then_some(m)
        }
        NodeKind::Text(t) => type_member(d, n, t, graphics),
        NodeKind::Group { .. } if n.visible && n.is_compound_shape() && !compound_shows(d, n) => None,
        NodeKind::Group { .. } | NodeKind::Layer { .. } if n.visible => {
            let art = reshaped_group(d, n, graphics, budget).unwrap_or_else(|| group_operands(d, n, graphics, budget));
            // The area of a compound shape is one path.
            let empty = matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !has_points(&art);
            Some(if empty { left_empty(n.id) } else { art })
        }
        _ => Some(n.clone()),
    }
}

/// Type `n` as the geometry effects of its group take it. Trap keeps the painted pieces a Pathfinder
/// effect makes of the letters. Otherwise the letters have the first style of the type. Inline graphics
/// either join their area or sit in front of them as separate shapes.
/// `None` for type that shows no shape.
fn type_member(d: &Document, n: &Node, t: &TextObject, graphics: Graphics) -> Option<Node> {
    if graphics == Graphics::LeftOut
        && n.visible
        && let Some(pieces) = operated_leaves(d, n)
    {
        return operated_type_member(d, n, t, pieces);
    }
    // [`Operands::take`] reports graphics past a limit.
    let drawn = if graphics.includes_inline() && n.visible { operands::inline_graphics(d, n, true).unwrap_or_default() } else { vec![] };
    // The one shape of a shape mode is painted anew. Trap and the pieces of the other operations take the gradients
    // where the type shows them.
    let style = if graphics == Graphics::Joined { style_of(n) } else { placed_style_of(d, n) };
    let mut m = type_operand(d, n, t, style);
    if graphics == Graphics::Apart {
        mark_fitted(&mut m, &style_of(n));
    }
    let emptied_letters = || shows_emptied_letters(d, n, t);
    if drawn.is_empty() {
        return if has_points(&m) { Some(on_its_plane(d, n, m)) } else { emptied_letters().then(|| left_empty(n.id)) };
    }
    if graphics == Graphics::Joined && !operands::operates_on_letters(n) {
        let area = joined_type_area(d, n, &m, &drawn).ok()?;
        *m.path_data_mut()? = area;
        m.appearance.effects.clear();
        m.extras_mut().perspective = None;
        return has_points(&m).then_some(m);
    }
    let letters = if has_points(&m) { Some(on_its_plane(d, n, m)) } else { emptied_letters().then(|| left_empty(n.id)) };
    Some(Node::group(n.id, letters.into_iter().chain(drawn).map(Arc::new).collect()))
}

/// The painted letter pieces with the type's geometry effects and perspective.
fn operated_type_member(d: &Document, n: &Node, t: &TextObject, mut pieces: Vec<Node>) -> Option<Node> {
    if pieces.is_empty() {
        return shows_emptied_letters(d, n, t).then(|| left_empty(n.id));
    }
    // The letter fills already have their gradients and patterns placed in document space.
    for piece in &mut pieces {
        piece.id = n.id;
        set_rows_aside(piece);
    }
    let mut art = Node::group(n.id, pieces.into_iter().map(Arc::new).collect());
    art.appearance.effects = n.appearance.effects.iter().filter(|e| vectorcraft_render::effects::is_geometry(&e.id)).cloned().collect();
    Some(on_its_plane(d, n, art))
}

/// The area of the letters as their effects and perspective draw them, united with the drawn graphics.
fn joined_type_area(d: &Document, n: &Node, letters: &Node, graphics: &[Node]) -> Result<PathData> {
    let mut art = reshaped_letters(d, letters).unwrap_or_else(|| letters.clone());
    if let Some(h) = n.projection() {
        vectorcraft_render::effects::project_leaves(&mut art, &h, Some(d));
    }
    operands::joined_graphics(d, &art, graphics)
}

/// Do the original letters supply an operand when a Pathfinder effect leaves them without area?
fn shows_emptied_letters(d: &Document, n: &Node, t: &TextObject) -> bool {
    n.combines_letters() && t.runs.iter().any(|r| r.inline.is_none() && !r.text.is_empty()) && shows_shape(d, n)
}

/// The clipping path `n` of a clip group as the geometry effects of the group take it: type as one path
/// of the region it clips to, with its own geometry effects and its perspective applied and without its
/// paint, which is no shape of the group.
fn clipping_operand(n: &Node) -> Node {
    if !matches!(n.kind, NodeKind::Text(_)) {
        return n.clone();
    }
    let (path, rule) = vectorcraft_render::effects::clip_outline(n).unwrap_or_default();
    Node::new(n.id, NodeKind::Path { path: PathData::from_bezpath(&path), rule, live: None, clipping: true, guide: false })
}

/// `m`, the letter art of type `n` ([`type_member`]), where the perspective of `n` shows it: reshaped by
/// its geometry effects and then projected, with its gradients. `m` as it is for type in no perspective, and
/// when those effects leave nothing of it, so that they do so in the group as well.
fn on_its_plane(d: &Document, n: &Node, m: Node) -> Node {
    use vectorcraft_render::effects;
    let Some(h) = n.projection() else { return m };
    let mut art = reshaped_letters(d, &m).unwrap_or_else(|| m.clone());
    if art.geometric_bounds().is_none() {
        return m;
    }
    if matches!(art.kind, NodeKind::Group { .. }) {
        art.extras_mut().drawn_object = true;
    }
    effects::project_leaves(&mut art, &h, Some(d));
    art
}

/// Apply object geometry effects to the letter path, keeping separate objects when the effects make them.
fn reshaped_letters(d: &Document, letters: &Node) -> Option<Node> {
    use vectorcraft_render::effects;
    effects::reshape(Some(d), letters, None).or_else(|| effects::shape_art(Some(d), letters, None))
}

/// Type `n` as one path of its letters, with the fills and strokes of `style` and its own geometry effects.
fn type_operand(d: &Document, n: &Node, t: &TextObject, style: Style) -> Node {
    let mut m = n.clone();
    let path = vectorcraft_render::effects::combined_type_outline(Some(d), n).unwrap_or_else(|| text_outline(&d.inline_resolved(t)));
    m.kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    m.appearance.items = style.appearance.items;
    m.appearance.effects.retain(|e| vectorcraft_render::effects::is_geometry(&e.id));
    set_rows_aside(&mut m);
    m
}

/// Hide the visible geometry effects of the fills and strokes of `n`, each with the [`ASIDE`] mark.
fn set_rows_aside(n: &mut Node) {
    use vectorcraft_render::effects;
    if n.appearance.items.iter().all(|i| i.effects().is_empty()) {
        return;
    }
    for e in n.appearance.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut()) {
        if e.visible && effects::is_geometry(&e.id) {
            if !e.params.is_object() {
                e.params = json!({});
            }
            if let Some(params) = e.params.as_object_mut() {
                params.insert(ASIDE.clone(), Value::Bool(true));
                e.visible = false;
            }
        }
    }
}

/// Show the effects that [`set_rows_aside`] hid on the shapes in `art` again. The art of one object
/// ([`vectorcraft_doc::NodeExtras::drawn_object`]) passes the effects left on it to its shapes, and gets
/// a shape without points when its own effects left nothing of it. That of an image is no shape.
fn finish_reshaped(art: &mut Node) {
    if art.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.params.get(ASIDE.as_str()).is_some())) {
        for e in art.appearance.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut()) {
            if e.params.as_object_mut().is_some_and(|params| params.remove(ASIDE.as_str()).is_some()) {
                e.visible = true;
            }
        }
    }
    let one_object = art.extras().drawn_object && !art.extras().drawn_instance;
    let image = is_drawn_image(art);
    let id = art.id;
    let left = if one_object { std::mem::take(&mut art.appearance.effects) } else { vec![] };
    let Some(children) = art.children_mut() else { return };
    if image {
        children.clear();
    } else if one_object && children.is_empty() {
        children.push(Arc::new(emptied(id)));
    }
    for c in children {
        let c = Arc::make_mut(c);
        finish_reshaped(c);
        add_effects(c, &left);
    }
}

/// Add `effects` after those of each shape in `n`.
fn add_effects(n: &mut Node, effects: &[Effect]) {
    if effects.is_empty() {
        return;
    }
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        children.iter_mut().for_each(|c| add_effects(Arc::make_mut(c), effects));
    } else {
        n.appearance.effects.extend_from_slice(effects);
    }
}

/// Is `n` the art of one image with its geometry effects applied, beside which the image's fills and
/// strokes are paths?
fn is_drawn_image(n: &Node) -> bool {
    fn holds_image(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Image(_)) || n.children().into_iter().flatten().any(|c| holds_image(c))
    }
    n.extras().drawn_object && !n.extras().drawn_instance && holds_image(n)
}

/// A path without points in place of object `id`, which its effects leave nothing of.
fn emptied(id: NodeId) -> Node {
    Node::path(id, PathData::default(), Appearance::default())
}

/// What stands for object `id`, which its effects leave nothing of, while the geometry effects of the
/// groups around it run: a group without members, with the mark of an object's art
/// ([`vectorcraft_doc::NodeExtras::drawn_object`]). Convert to Shape and some plug-ins give a path without
/// points an area. [`finish_reshaped`] puts an [`emptied`] path in it.
fn left_empty(id: NodeId) -> Node {
    let mut n = Node::group(id, vec![]);
    n.extras_mut().drawn_object = true;
    n
}

/// Is `n` one object's art that its effects leave nothing of ([`left_empty`])?
fn is_left_empty(n: &Node) -> bool {
    let extras = n.extras();
    extras.drawn_object && !extras.drawn_instance && matches!(&n.kind, NodeKind::Group { children, .. } if children.is_empty())
}

/// Is there a leaf shape in `n` that is shown, with points or without, or an object that its effects
/// leave nothing of?
fn shows_leaf(n: &Node) -> bool {
    n.visible
        && match &n.kind {
            _ if is_left_empty(n) => true,
            NodeKind::Group { .. } | NodeKind::Layer { .. } => !is_drawn_image(n) && unclipping_shapes(n).any(|c| shows_leaf(c)),
            NodeKind::Path { guide, clipping, .. } => !guide && !clipping,
            _ => matches!(n.kind, NodeKind::Compound { .. } | NodeKind::Text(_)),
        }
}

/// The shapes that the geometry effects of `n` leave of what it shows ([`reshaped_art`]); empty when
/// they leave nothing. `None` for an object without such effects.
fn reshaped_leaves(d: &Document, n: &Node) -> Option<Vec<Node>> {
    let art = reshaped_art(d, n, Graphics::LettersArea, &SymbolArtBudget::default())?;
    let mut lv = vec![];
    shown_pf_leaves(d, &art, &mut lv);
    lv.retain(has_points);
    Some(lv)
}

/// [`pf_leaves`] with the effects of the groups: a group, layer or compound shape with a Pathfinder
/// effect or geometry effects is the shapes those effects leave ([`operated_leaves`],
/// [`reshaped_leaves`]).
pub(crate) fn shown_pf_leaves(d: &Document, n: &Node, out: &mut Vec<Node>) {
    if !n.visible {
        return;
    }
    if let Some(lv) = reshaped_leaves(d, n).or_else(|| operated_leaves(d, n)) {
        out.extend(lv);
        return;
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let hook = |c: &Node| vectorcraft_render::effects::outline_object(Some(d), c);
            match vectorcraft_render::effects::compound_shape_art(Some(d), n, Some(&hook)) {
                Some(art) => out.push(art),
                None => unclipping_shapes(n).for_each(|c| shown_pf_leaves(d, c, out)),
            }
        }
        _ => leaves(n, out),
    }
}

/// Do the Pathfinder and geometry effects of `n`, or of a group, layer or compound shape in it, leave
/// nothing of the shapes shown there?
pub(crate) fn effect_leaves_nothing(d: &Document, n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    match (reshaped_leaves(d, n).or_else(|| operated_leaves(d, n)), &n.kind) {
        (Some(lv), _) => lv.is_empty() && shows_shape(d, n),
        (None, NodeKind::Group { .. } | NodeKind::Layer { .. }) if !n.is_compound_shape() => {
            unclipping_shapes(n).any(|c| effect_leaves_nothing(d, c))
        }
        _ => false,
    }
}

/// Is `e` a visible Pathfinder effect that gives the members other shapes
/// ([`vectorcraft_render::effects::replaces_members`])? Trap does not.
fn operates(e: &Effect) -> bool {
    vectorcraft_render::effects::replaces_members(e)
}

/// The place among the effects of `n` of the last one that [`operates`]; `None` when the canvas
/// applies none, as on a clip group.
fn last_operation(n: &Node) -> Option<usize> {
    n.appearance.effects.iter().rposition(operates).filter(|_| vectorcraft_render::effects::has_pathfinder(n))
}

/// The shapes that the visible Pathfinder effects of `n`, a group, layer or compound shape, leave of
/// its members or its area, without the effects; empty when they leave nothing. Each shape of a
/// compound shape has the fills, strokes, opacity and blend mode of the compound shape. Those of a
/// group or layer are left out, and each shape there has a member's name ([`name_pieces`]). The clipping
/// path of a clipping layer is one of the members, and does not clip the shapes. The traps of a Trap
/// effect are operands of the effects after it, and are left out when none operates after it. Type
/// gives the painted shapes its Pathfinder effects leave, with its name, opacity and blend mode.
/// As with plain type, its object-level geometry effects stay unapplied. `None` for an object without
/// such an effect, and past a live Pathfinder's budget, where the effect is not applied.
pub(crate) fn operated_leaves(d: &Document, n: &Node) -> Option<Vec<Node>> {
    use vectorcraft_render::effects;
    if n.combines_letters() && n.appearance.effects.iter().any(operates) {
        let mut pieces = effects::combined_type_pieces(Some(d), n)?;
        pieces.retain(has_points);
        for piece in &mut pieces {
            Style::of(piece).within(n).apply(piece);
            piece.name = n.name.clone();
        }
        return Some(pieces);
    }
    let last = last_operation(n)?;
    let mut m = n.clone();
    m.appearance.effects.truncate(last + 1);
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    let pieces = effects::pathfinder_children(Some(d), &m, Some(&hook))?;
    // Past the budget the members themselves come back; an operation makes new shapes.
    if let (Some(piece), Some(member)) = (pieces.first(), members(n).first())
        && Arc::ptr_eq(piece, member)
    {
        return None;
    }
    let mut out: Vec<Node> = pieces.into_iter().filter(|p| !p.is_ruler_guide()).map(Arc::unwrap_or_clone).collect();
    if n.is_compound_shape() {
        paint_as_compound_shape(n, &mut out);
    } else {
        name_pieces(n, &mut out);
    }
    Some(out)
}

/// Name `pieces`, the shapes that the Pathfinder effects of group or layer `n` leave, as the panel
/// names a result: Add, Intersect and Exclude give the backmost name among the shown members, and the
/// other effects the name of the shape a piece comes from, or else the backmost name in the member
/// that holds that shape.
fn name_pieces(n: &Node, pieces: &mut [Node]) {
    fn backmost_name(n: &Node) -> Option<&String> {
        if !n.visible {
            return None;
        }
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } if !n.is_compound_shape() => shape_members(n).find_map(|c| backmost_name(c)),
            NodeKind::Path { guide: true, .. } => None,
            _ => n.name.as_ref(),
        }
    }
    let joins = |e: &Effect| matches!(e.id.as_str(), "pathfinder.add" | "pathfinder.intersect" | "pathfinder.exclude");
    if n.appearance.effects.iter().filter(|e| operates(e)).all(joins) {
        let name = shape_members(n).find_map(|c| backmost_name(c));
        pieces.iter_mut().for_each(|p| p.name = name.cloned());
        return;
    }
    let mut names: HashMap<NodeId, &String> = HashMap::new();
    for member in shape_members(n) {
        let shared = backmost_name(member);
        member.walk(&mut |c| {
            if let Some(name) = c.name.as_ref().or(shared) {
                names.insert(c.id, name);
            }
        });
    }
    for p in pieces {
        p.name = names.get(&p.id).map(|name| (*name).clone());
    }
}

/// Give `pieces`, the shapes that the Pathfinder effects of compound shape `n` leave, the paint `n`
/// draws them with: its fills and strokes, below or above the stroke that Outline gives a piece as
/// its contents slot says, inside its opacity and blend mode. An unplaced gradient spans all the
/// pieces.
fn paint_as_compound_shape(n: &Node, pieces: &mut [Node]) {
    let mut own = (*n.appearance).clone();
    if pieces.len() > 1
        && let Some(bounds) = pieces.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b))
    {
        own.pin_gradients(bounds);
    }
    let (below, above) = own.split_contents();
    for piece in pieces {
        let drawn = std::mem::take(&mut piece.appearance.items).into_iter().filter(vectorcraft_render::effects::draws);
        piece.appearance.items = below.iter().cloned().chain(drawn).chain(above.iter().cloned()).collect();
        Style::of(piece).within(n).apply(piece);
    }
}

/// Does `n` show a shape that a Pathfinder operation can take, whatever the effects on it, in its
/// groups and in the art of its symbol instances leave? A clipping path is such a shape only in a
/// layer with a Pathfinder effect, which takes it as a member. The inline graphics of type are such
/// shapes in a compound shape or an object with a Pathfinder effect, which take them with the letters.
/// Elsewhere type shows only its letters here, and the operation takes the graphics separately.
fn shows_shape(d: &Document, n: &Node) -> bool {
    shows_shape_in(d, n, false)
}

/// [`shows_shape`] with the inline graphics of all type in `n` when `combined`, as for `n` in a compound shape
/// or an object with a Pathfinder effect.
fn shows_shape_in(d: &Document, n: &Node, combined: bool) -> bool {
    use vectorcraft_render::effects;
    if !n.visible {
        return false;
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } if last_operation(n).is_none() => {
            let combined = combined || n.is_compound_shape();
            unclipping_shapes(n).any(|c| shows_shape_in(d, c, combined))
        }
        // Type that clips is its letters alone.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => shape_members(n).any(|c| shows_shape_in(d, c, !n.clips_by(c))),
        NodeKind::Text(t) if !combined => effects::has_letters(&d.inline_resolved(t)),
        _ => {
            let hook = |c: &Node| effects::outline_object(Some(d), c);
            effects::takes_part(Some(d), n, Some(&hook))
        }
    }
}

/// Does compound shape `n` show a shape or have an area? One with only hidden members does not. One
/// past the budget of the live operations takes part as its members.
fn compound_shows(d: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects;
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    shows_shape(d, n) || effects::compound_shape_art(Some(d), n, Some(&hook)).is_none_or(|art| has_points(&art))
}

/// [`leaves`] as a Pathfinder operation takes them: a compound shape is one shape, the area it
/// draws painted as it is, with the symbol instances among its members as their symbols' art from
/// `d` (its members as they are past a live Pathfinder's budget). A hidden object, and everything in a
/// hidden group, is left out. The effects of the groups are not applied: see [`shown_pf_leaves`] and
/// [`Operands::take`].
pub(crate) fn pf_leaves(d: &Document, n: &Node, out: &mut Vec<Node>) {
    if !n.visible {
        return;
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let hook = |c: &Node| vectorcraft_render::effects::outline_object(Some(d), c);
            match vectorcraft_render::effects::compound_shape_art(Some(d), n, Some(&hook)) {
                Some(art) => out.push(art),
                None => unclipping_shapes(n).for_each(|c| pf_leaves(d, c, out)),
            }
        }
        _ => leaves(n, out),
    }
}

/// The region a clip group's members show through: its clipping path's outline
/// ([`vectorcraft_render::effects::clip_outline`]), cut by the clip groups around it.
struct Clip {
    path: PathData,
    rule: FillRule,
    nested: bool,
}

impl Clip {
    fn empty() -> Self {
        Self { path: PathData::default(), rule: FillRule::NonZero, nested: false }
    }

    fn is_subprecision_nested(&self, precision: f64) -> bool {
        self.nested && path_outline::control_bounds(&self.path).is_some_and(|bounds| unite_bounds_below_precision(bounds, precision))
    }
}

/// Does the outline use any nonfinite coordinates?
fn has_invalid_coordinates(path: &PathData) -> bool {
    path.subpaths.iter().flat_map(path_outline::control_points).any(|p| !p.is_finite())
}

/// A Pathfinder operation's leaf shape ([`pf_leaves`]) with the region its clip groups show it
/// through, `None` outside any clip group. It is an [`empty_operand`] where a group's effects leave
/// nothing.
type ClippedLeaf = (Node, Option<Arc<Clip>>);

/// What a group, layer or compound shape takes part as when its Pathfinder and geometry effects leave
/// nothing of the shapes it shows, and a shape in it that its geometry effects leave no points of: a
/// shape without area.
fn empty_operand(n: &Node) -> Node {
    Node::group(n.id, vec![])
}

/// Is `leaf`, a leaf of [`Operands::take`], an [`empty_operand`]? The other leaves are paths,
/// compound paths and type.
fn is_empty_operand(leaf: &Node) -> bool {
    matches!(leaf.kind, NodeKind::Group { .. })
}

/// The path of a leaf of [`Operands::take`] ([`node_path`]), without contours for an
/// [`empty_operand`].
fn operand_path(leaf: &Node) -> Option<(PathData, FillRule)> {
    if is_empty_operand(leaf) { Some((PathData::default(), FillRule::NonZero)) } else { node_path(leaf) }
}

/// Is `n`, or a visible object in it that takes part in Pathfinder operations ([`shape_members`]), a
/// compound shape too complex to combine ([`vectorcraft_render::effects::compound_shape_too_complex`]),
/// or a clip group whose clipping path clips by only some of its members
/// ([`vectorcraft_render::effects::clips_partly`])? Without `clips`, only the clipping paths in art that
/// a live Pathfinder effect takes its shapes from count.
fn holds_uncombined(d: &Document, n: &Node, clips: bool) -> bool {
    use vectorcraft_render::effects::{clips_partly, compound_shape_too_complex, measuring_effects, outline_object, stroke::without_lobe_fallback};

    let hook = |c: &Node| outline_object(Some(d), c);
    let shape_refused = || without_lobe_fallback(|| measuring_effects(|| compound_shape_too_complex(Some(d), n, Some(&hook))));
    let clips = clips || last_operation(n).is_some();
    let takes = |c: &Arc<Node>| clips || !n.clipping_path().is_some_and(|clip| Arc::ptr_eq(clip, c));
    n.visible
        && (clips && n.clipping_path().is_some_and(|clip| clips_partly(clip))
            || n.is_compound_shape() && shape_refused()
            || shape_members(n).any(|c| takes(c) && holds_uncombined(d, c, clips)))
}

/// The error of Pathfinder command `label` for art that [`holds_uncombined`] shapes.
fn too_complex(label: &str) -> EngineError {
    EngineError::Other(format!("{label}: {}", po::PathOpsError::TooComplex))
}

/// The region that clipping path `first` shows the members of its clip group through, inside
/// `outer`, the region of the clip groups around that one.
fn clip_region(first: &Node, outer: Option<&Clip>, precision: f64) -> Result<Clip> {
    let region = match vectorcraft_render::effects::clip_outline(first) {
        Some((outline, rule)) => Clip { path: PathData::from_bezpath(&outline), rule, nested: false },
        None => Clip::empty(),
    };
    if has_invalid_coordinates(&region.path) {
        return Err(EngineError::Other("paths contain invalid coordinates".into()));
    }
    let Some(outer) = outer.filter(|_| !region.path.is_empty()) else { return Ok(region) };
    let path = po::try_boolean(&region.path, region.rule, &outer.path, outer.rule, BoolOp::Intersect, precision)
        .map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(Clip { path, rule: FillRule::NonZero, nested: true })
}

/// `path`, filled by `rule`, where `clip` shows it: its area intersected with the region, filled
/// non-zero, and with `lines` (Divide, whose open contours cut) its open contours' parts inside the
/// region, so their hidden parts cut nothing. Coordinates of its outline that are not finite are an error.
fn clipped(path: PathData, rule: FillRule, clip: &Clip, lines: bool, precision: f64) -> Result<(PathData, FillRule)> {
    if has_invalid_coordinates(&path) {
        return Err(EngineError::Other("paths contain invalid coordinates".into()));
    }
    let (Some(within), Some(bounds)) = (path_outline::control_bounds(&clip.path), path_outline::control_bounds(&path)) else {
        return Ok((PathData::default(), rule));
    };
    if within.intersect(bounds).is_zero_area() && !bounds.is_zero_area() {
        // Wholly outside the region (a line's bounds may be flat, so only an area's are trusted).
        return Ok((PathData::default(), rule));
    }
    let (open, closed): (Vec<SubPath>, Vec<SubPath>) =
        if lines { path.subpaths.into_iter().partition(|sp| !sp.closed) } else { (vec![], path.subpaths) };
    let mut subs = vec![];
    if !closed.is_empty() {
        let area = po::try_boolean(&PathData::new(closed), rule, &clip.path, clip.rule, BoolOp::Intersect, precision)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        subs.extend(area.subpaths);
    }
    if !open.is_empty() {
        let open = PathData::new(open);
        // Each segment is sampled at least every 1/16 of the region's shorter side (and 24 times),
        // and the crossings found are refined: a part of the region narrower than that, which a
        // line crosses between two samples, can be missed.
        let step = (within.width().min(within.height()) / 16.0).max(precision);
        let outline = clip.path.to_bezpath();
        let outside = |q| !craft_geom::hit::fill_contains(&outline, clip.rule, q);
        match super::draw2::erase_outline(&open, step, &outside) {
            Some(pieces) => subs.extend(pieces.into_iter().flat_map(|p| p.subpaths)),
            None => subs.extend(open.subpaths),
        }
    }
    Ok((PathData::new(subs), FillRule::NonZero))
}

/// The rectangle that `path` is when it has four straight sides along the axes and nothing else.
fn upright_rectangle(path: &PathData) -> Option<Rect> {
    let [sub] = path.subpaths.as_slice() else { return None };
    if !sub.closed || sub.anchors.len() != 4 || sub.anchors.iter().any(|a| a.has_in() || a.has_out()) {
        return None;
    }
    let corners: Vec<_> = sub.anchors.iter().map(|a| a.p).collect();
    let [a, b, c, d] = corners[..] else { return None };
    // The region of nested clips comes from a path operation, which can round.
    let same = |from: f64, to: f64| (from - to).abs() <= 1e-9;
    let level_first = same(a.y, b.y) && same(b.x, c.x) && same(c.y, d.y) && same(d.x, a.x);
    let upright_first = same(a.x, b.x) && same(b.y, c.y) && same(c.x, d.x) && same(d.y, a.y);
    let rect = Rect::from_points(a, c);
    ((level_first || upright_first) && rect.area() > 0.0).then_some(rect)
}

/// Does `clip` show all of `path`, filled by `rule`, without cutting it? It is certain only for closed contours
/// more than `precision` inside a rectangle along the axes that fill more than a sliver thinner than `precision`.
/// `false` for every other path.
fn shown_whole(path: &PathData, rule: FillRule, clip: &Clip, precision: f64) -> bool {
    let Some(within) = upright_rectangle(&clip.path) else { return false };
    let within = within.inset(-precision);
    if !path.subpaths.iter().all(|sub| sub.closed) || has_invalid_coordinates(path) {
        return false;
    }
    let inside = |b: Rect| within.x0 < b.x0 && b.x1 < within.x1 && within.y0 < b.y0 && b.y1 < within.y1;
    if !path_outline::control_bounds(path).is_some_and(inside) {
        return false;
    }
    let filled = match rule {
        FillRule::NonZero => path.subpaths.iter().map(SubPath::area).sum::<f64>().abs(),
        FillRule::EvenOdd => po::try_area(path, rule).unwrap_or(0.0),
    };
    2.0 * filled > precision * path.to_bezpath().perimeter(1e-3)
}

/// Tests: how many paths [`unite_operand`] cut by a clip on this thread.
#[cfg(test)]
thread_local! {
    static UNITE_CUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `path`, filled by `rule`, as Unite takes it where `clip` shows it: the path itself when the clip cuts nothing
/// off it ([`shown_whole`]), else what [`clipped`] gives.
fn unite_operand(path: PathData, rule: FillRule, clip: &Clip, precision: f64) -> Result<(PathData, FillRule)> {
    if shown_whole(&path, rule, clip, precision) {
        return Ok((path, rule));
    }
    #[cfg(test)]
    UNITE_CUTS.set(UNITE_CUTS.get() + 1);
    clipped(path, rule, clip, false, precision)
}

fn shape_node_styled(d: &mut Document, path: PathData, style: &Style) -> Node {
    let mut n = shape_node(d, path, None);
    style.apply(&mut n);
    n
}

/// Lists of nodes that go in place of objects, or directly above them; an empty list in place of
/// an object removes it. When the objects are [`separate`], [`Beside::put`] holds each list and
/// leaves the tree as it is, and [`Beside::finish`] inserts them all in one pass over the children
/// of each parent ([`Document::insert_beside`]). Otherwise [`Beside::put`] inserts each list at
/// once, where its object is at that moment.
pub(crate) struct Beside {
    replace: bool,
    waiting: Option<Vec<(NodeId, Vec<Node>)>>,
}

impl Beside {
    /// Lists that go in place of objects among `ids`.
    pub(crate) fn replacing(d: &Document, ids: &[NodeId]) -> Self {
        Beside { replace: true, waiting: separate(d, ids).then(Vec::new) }
    }

    /// Lists that go directly above objects among `ids`.
    pub(crate) fn above(d: &Document, ids: &[NodeId]) -> Self {
        Beside { replace: false, waiting: separate(d, ids).then(Vec::new) }
    }

    /// Put `nodes`, in their order, in place of object `id` or directly above it.
    pub(crate) fn put(&mut self, d: &mut Document, id: NodeId, nodes: Vec<Node>) -> Result<()> {
        if let Some(waiting) = &mut self.waiting {
            waiting.push((id, nodes));
            return Ok(());
        }
        let (parent, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
        let at = if self.replace {
            d.remove(id)?;
            idx
        } else {
            idx + 1
        };
        for (k, n) in nodes.into_iter().enumerate() {
            d.insert(parent, at + k, n)?;
        }
        Ok(())
    }

    /// Insert the lists that [`Beside::put`] held.
    pub(crate) fn finish(self, d: &mut Document) -> Result<()> {
        match self.waiting {
            Some(waiting) if !waiting.is_empty() => Ok(d.insert_beside(waiting, self.replace)?),
            _ => Ok(()),
        }
    }
}

/// Whether object `id` is a key of a blend. A command that cuts it up keeps the pieces in its
/// place as one object: each object more would be another key, and the blend would place and step
/// all of them anew.
pub(crate) fn is_blend_key(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Blend { .. }))
}

/// `nodes`, which go in place of object `id`. When `id` is a key of a blend ([`is_blend_key`]),
/// they become one object. The pieces of a path that look alike become one path with the contours
/// of all, so the blend still steps between paths, and it takes `id` and the name and axes of
/// that object, as a piece on its own does. Others become a group.
pub(crate) fn as_one_key(d: &mut Document, id: NodeId, mut nodes: Vec<Node>) -> Vec<Node> {
    if nodes.is_empty() || !is_blend_key(d, id) {
        return nodes;
    }
    let is_path = |n: &&Node| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let key = d.node(id).filter(is_path);
    if let [one] = &mut nodes[..] {
        if let Some(key) = key.filter(|_| is_path(&&*one)) {
            (one.id, one.name, one.bbox_angle) = (id, key.name.clone(), key.bbox_angle);
        }
        return nodes;
    }
    if let Some(key) = key
        && let Some(parts) = nodes.iter().map(contours_and_rest).collect::<Option<Vec<_>>>()
        && let Some((_, first)) = parts.first()
        && parts.iter().all(|(_, n)| n == first)
    {
        let mut one = first.clone();
        (one.id, one.name, one.bbox_angle) = (id, key.name.clone(), key.bbox_angle);
        if let NodeKind::Path { path, .. } = &mut one.kind {
            *path = PathData::new(parts.into_iter().flat_map(|p| p.0).collect());
        }
        return vec![one];
    }
    vec![Node::new(d.alloc_id(), NodeKind::Group { children: nodes.into_iter().map(Arc::new).collect(), clip: false })]
}

/// The contours of path or compound path `n`, and a path without contours, id, name or axes that
/// looks like it. None for other objects.
fn contours_and_rest(n: &Node) -> Option<(Vec<SubPath>, Node)> {
    let (contours, rule, clipping, guide) = match &n.kind {
        NodeKind::Path { path, rule, clipping, guide, .. } => (path.subpaths.clone(), *rule, *clipping, *guide),
        NodeKind::Compound { children, rule } => {
            let members: Option<Vec<_>> = children.iter().map(|c| c.path_data().map(|p| p.subpaths.clone())).collect();
            (members?.concat(), *rule, false, false)
        }
        _ => return None,
    };
    let mut rest = n.clone();
    (rest.id, rest.name, rest.bbox_angle) = (NodeId(0), None, 0.0);
    rest.kind = NodeKind::Path { path: PathData::default(), rule, live: None, clipping, guide };
    Some((contours, rest))
}

/// Remove `ids` through a [`Beside`], which removes them in one pass when they are [`separate`].
pub(crate) fn remove_each(d: &mut Document, ids: &[NodeId]) -> Result<()> {
    let mut gone = Beside::replacing(d, ids);
    for id in ids {
        gone.put(d, *id, vec![])?;
    }
    gone.finish(d)
}

// ---------- Pathfinder ----------

/// Pathfinder panel › Pathfinder Options (`object.pathfinder.options`, the `pathfinder` preference
/// group), which every Shape Mode and Pathfinder operation of the panel uses.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PathfinderOptions {
    /// How closely results follow the paths (pt): they are refit to within it and pieces thinner
    /// than it are dropped ([`po::pathfinder_with`]). Unite, Exclude and Merge join edges with a gap
    /// of at most this precision, up to 10 micrometers ([`close_gaps`]).
    pub precision: f64,
    /// Results lose the anchors that don't change their shape (to within `precision`).
    pub remove_redundant_points: bool,
    /// Divide and Outline leave out the pieces of objects with no fill.
    pub remove_unpainted: bool,
}

impl Default for PathfinderOptions {
    fn default() -> Self {
        Self { precision: po::DEFAULT_PRECISION, remove_redundant_points: false, remove_unpainted: false }
    }
}

/// The range of Pathfinder Options › Precision (pt), which a Pathfinder effect's `precision` shares.
pub const PATHFINDER_PRECISION_RANGE: std::ops::RangeInclusive<f64> = vectorcraft_render::effects::PATHFINDER_EFFECT_PRECISION;

impl PathfinderOptions {
    /// These options with those `p` names (`precision` in pt or a string with a unit), or why `p`
    /// can't set them.
    pub(crate) fn merged(&self, p: &Value) -> std::result::Result<Self, String> {
        let given = match p {
            Value::Null => return Ok(*self),
            Value::Object(given) => given,
            _ => return Err("`pathfinder` must be an object".into()),
        };
        let mut o = *self;
        for (key, v) in given {
            let flag = || v.as_bool().ok_or_else(|| format!("`{key}` must be true or false"));
            match key.as_str() {
                "precision" => {
                    o.precision =
                        len_param(p, key).filter(|v| PATHFINDER_PRECISION_RANGE.contains(v)).ok_or("precision must be from 0.001 to 10 pt")?;
                }
                "removeRedundantPoints" => o.remove_redundant_points = flag()?,
                "removeUnpainted" => o.remove_unpainted = flag()?,
                k => {
                    let path = "pathfinder";
                    return Err(format!("unknown option `{path}.{k}`"));
                }
            }
        }
        Ok(o)
    }
}

fn pathfinder_options(s: &mut Session, p: &Value) -> Result<Value> {
    s.prefs.pathfinder = s.prefs.pathfinder.merged(p).map_err(|e| bad("object.pathfinder.options", e))?;
    Ok(json!(s.prefs.pathfinder))
}

/// The last part of the id of `op`'s command (`object.pathfinder.…`).
fn pf_id(op: PathfinderOp) -> &'static str {
    match op {
        PathfinderOp::Unite => "unite",
        PathfinderOp::MinusFront => "minusFront",
        PathfinderOp::Intersect => "intersect",
        PathfinderOp::Exclude => "exclude",
        PathfinderOp::Divide => "divide",
        PathfinderOp::Trim => "trim",
        PathfinderOp::Merge => "merge",
        PathfinderOp::Crop => "crop",
        PathfinderOp::Outline => "outline",
        PathfinderOp::MinusBack => "minusBack",
        PathfinderOp::HardMix => "hardMix",
        PathfinderOp::SoftMix => "softMix",
    }
}

fn pf_label(op: PathfinderOp) -> &'static str {
    match op {
        PathfinderOp::Unite => "Unite",
        PathfinderOp::MinusFront => "Minus Front",
        PathfinderOp::Intersect => "Intersect",
        PathfinderOp::Exclude => "Exclude",
        PathfinderOp::Divide => "Divide",
        PathfinderOp::Trim => "Trim",
        PathfinderOp::Merge => "Merge",
        PathfinderOp::Crop => "Crop",
        PathfinderOp::Outline => "Outline",
        PathfinderOp::MinusBack => "Minus Back",
        PathfinderOp::HardMix => "Hard Mix",
        PathfinderOp::SoftMix => "Soft Mix",
    }
}

/// The Pathfinder Options in the preferences, as the panel's operations and a new Pathfinder effect
/// take them.
pub(crate) fn current_pf_options(s: &Session) -> PathfinderOptions {
    let mut stored = s.prefs.pathfinder;
    if !PATHFINDER_PRECISION_RANGE.contains(&stored.precision) {
        // A preferences file edited by hand: the default, rather than refitting everything away.
        stored.precision = po::DEFAULT_PRECISION;
    }
    stored
}

/// The Pathfinder Options an operation uses: those `p` gives, else the preferences'. They join the
/// command's journal entry, so replaying it gives the same result whatever the preferences are then.
fn pf_options(s: &mut Session, p: &Value, id: &str) -> Result<PathfinderOptions> {
    let stored = current_pf_options(s);
    let keys = ["precision", "removeRedundantPoints", "removeUnpainted"];
    let given: serde_json::Map<String, Value> =
        p.as_object().into_iter().flatten().filter(|(k, _)| keys.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let options = stored.merged(&Value::Object(given)).map_err(|e| bad(id, e))?;
    s.note_journal("precision", json!(options.precision));
    s.note_journal("removeRedundantPoints", json!(options.remove_redundant_points));
    s.note_journal("removeUnpainted", json!(options.remove_unpainted));
    Ok(options)
}

/// Commands that journal the effective stroke trimming setting, which inserted menu steps also keep.
pub const TRIM_PARAM_COMMANDS: &[&str] = &[
    "addon.cleanup.fix",
    "addon.cutting.bridges",
    "addon.cutting.weed",
    "brush.delete",
    "effect.expandAppearance",
    "object.compoundShape.expand",
    "object.envelope.expand",
    "object.expand",
    "object.expandBrush",
    "object.flattenTransparency",
    "object.intertwine.arrange",
    "object.path.outlineStroke",
    "object.pathfinder.unite",
    "object.pathfinder.minusFront",
    "object.pathfinder.intersect",
    "object.pathfinder.exclude",
    "object.pathfinder.divide",
    "object.pathfinder.trim",
    "object.pathfinder.merge",
    "object.pathfinder.crop",
    "object.pathfinder.outline",
    "object.pathfinder.minusBack",
    "object.pathfinder.trap",
    "object.rasterize",
    "shapeBuilder.copyRegion",
    "type.createOutlines",
];

/// Warning when an outline that was too complex to unite fell back to keeping lobes.
pub const LOBE_FALLBACK_WARNING: &str = "A stroke outline was too complex to trim, so it kept its inner lobes.";

/// Journal the trimming override or effective preference, run the command with that setting,
/// and report any outline fallback and any brush stroke cut at its limit in its result.
pub(super) fn with_trim_param(s: &mut Session, p: &Value, cmd: &str, run: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    debug_assert!(TRIM_PARAM_COMMANDS.contains(&cmd), "{cmd} journals trimInnerStrokeLobes");
    let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), cmd)?;
    s.note_journal("trimInnerStrokeLobes", json!(trim));
    with_stroke_warnings(trim, WARNING_DETAIL_COMMANDS.contains(&cmd), || run(s))
}

/// Commands whose results list each warning in `warningDetails` as well as joining them in `warning`.
const WARNING_DETAIL_COMMANDS: &[&str] = &[
    "effect.expandAppearance",
    "object.flattenTransparency",
    "object.pathfinder.unite",
    "object.pathfinder.minusFront",
    "object.pathfinder.intersect",
    "object.pathfinder.exclude",
    "object.pathfinder.divide",
    "object.pathfinder.trim",
    "object.pathfinder.merge",
    "object.pathfinder.crop",
    "object.pathfinder.outline",
    "object.pathfinder.minusBack",
    "object.rasterize",
];

/// Run with the requested trimming setting and add any outline fallback and any brush stroke cut at its
/// limit to the reply.
pub(super) fn with_trim_warning(trim: bool, run: impl FnOnce() -> Result<Value>) -> Result<Value> {
    with_stroke_warnings(trim, false, run)
}

/// Run with the requested trimming setting and add any outline fallback and any brush stroke cut at its
/// limit to the reply's `warning`, and to its `warningDetails` when the reply has them or `details` asks
/// for them.
fn with_stroke_warnings(trim: bool, details: bool, run: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let cut_before = vectorcraft_brush::strokes_cut();
    let (result, fallback) = if trim { with_lobe_fallback(|| with_trim_inner_lobes(true, run)) } else { (with_trim_inner_lobes(false, run), false) };
    let mut result = result?;
    if let Some(fields) = result.as_object_mut() {
        for warning in fallback.then_some(LOBE_FALLBACK_WARNING).into_iter().chain(super::rasterfx::cut_brush_warning(cut_before)) {
            add_warning(fields, warning, details);
        }
    }
    Ok(result)
}

/// Add `warning` to the `warning` of a reply's `fields` unless it is there already, and to the
/// `warningDetails` when there are any or `details` asks for them.
fn add_warning(fields: &mut serde_json::Map<String, Value>, warning: &str, details: bool) {
    let joined = match fields.get("warning").and_then(Value::as_str) {
        // A nested command's reply that the enclosing one passes on can already carry it.
        Some(given) if given.contains(warning) => return,
        Some(given) if !given.is_empty() => format!("{given}; {warning}"),
        _ => warning.to_string(),
    };
    fields.insert("warning".into(), json!(joined));
    match fields.get_mut("warningDetails").and_then(Value::as_array_mut) {
        Some(list) => list.push(json!(warning)),
        None if details => {
            fields.insert("warningDetails".into(), json!([warning]));
        }
        None => {}
    }
}

/// A brush stroke cut at its limit is in the reply once, with the trimming of inner lobes on or off, and
/// in `warningDetails` only for the commands that have them.
#[cfg(test)]
#[test]
fn commands_that_outline_strokes_report_a_cut_brush_stroke() {
    use vectorcraft_brush::{STROKE_CUT, restore_strokes_cut, strokes_cut};

    let mut s = Session::new();
    for trim in [true, false] {
        let params = json!({"trimInnerStrokeLobes": trim});
        for (cmd, details) in [("object.path.outlineStroke", Value::Null), ("effect.expandAppearance", json!([STROKE_CUT]))] {
            let cut = with_trim_param(&mut s, &params, cmd, |s| {
                with_trim_param(s, &params, cmd, |_| {
                    restore_strokes_cut(strokes_cut() + 1);
                    Ok(json!({}))
                })
            })
            .unwrap();
            assert_eq!((&cut["warning"], &cut["warningDetails"]), (&json!(STROKE_CUT), &details), "{cmd}, trim: {trim}");
            let whole = with_trim_param(&mut s, &params, cmd, |_| Ok(json!({}))).unwrap();
            assert_eq!(whole, json!({}), "{cmd}, trim: {trim}");
        }
    }
}

/// Pathfinder, Rasterize, Flatten Transparency and Expand Appearance list an outline fallback in
/// `warningDetails`, whether it is their only warning or joins others; commands without the field
/// do not gain it.
#[cfg(test)]
#[test]
fn trim_param_lists_lobe_fallback_in_warning_details() {
    use vectorcraft_render::effects::stroke::note_lobe_fallback;

    let mut s = Session::new();
    let trim = json!({"trimInnerStrokeLobes": true});
    for cmd in ["object.rasterize", "object.flattenTransparency", "effect.expandAppearance", "object.pathfinder.unite"] {
        let alone = with_trim_param(&mut s, &trim, cmd, |_| {
            note_lobe_fallback();
            Ok(json!({"id": 1}))
        })
        .unwrap();
        assert_eq!(alone, json!({"id": 1, "warning": LOBE_FALLBACK_WARNING, "warningDetails": [LOBE_FALLBACK_WARNING]}), "{cmd}");
        let joined = with_trim_param(&mut s, &trim, cmd, |_| {
            note_lobe_fallback();
            Ok(json!({"id": 1, "warning": "Existing warning", "warningDetails": ["Existing warning"]}))
        })
        .unwrap();
        assert_eq!(joined["warningDetails"], json!(["Existing warning", LOBE_FALLBACK_WARNING]), "{cmd}");
    }
    let plain = with_trim_param(&mut s, &trim, "object.expand", |_| {
        note_lobe_fallback();
        Ok(json!({"ids": [1]}))
    })
    .unwrap();
    assert_eq!(plain, json!({"ids": [1], "warning": LOBE_FALLBACK_WARNING}));
}

/// An enclosing command that passes on a nested command's warning reports the fallback once.
#[cfg(test)]
#[test]
fn trim_param_reports_a_passed_on_lobe_fallback_once() {
    use vectorcraft_render::effects::stroke::note_lobe_fallback;

    let mut s = Session::new();
    let params = json!({"trimInnerStrokeLobes": true});
    let result = with_trim_inner_lobes(false, || {
        with_trim_param(&mut s, &params, "object.expand", |s| {
            let expanded = with_trim_param(s, &json!({}), "effect.expandAppearance", |_| {
                note_lobe_fallback();
                Ok(json!({"ids": [1], "warning": "Existing warning"}))
            })?;
            Ok(json!({"ids": [1], "warning": expanded["warning"]}))
        })
    })
    .unwrap();
    assert_eq!(result, json!({"ids": [1], "warning": format!("Existing warning; {LOBE_FALLBACK_WARNING}")}));
}

/// A nested outline fallback reaches the enclosing command and joins its existing warning.
#[cfg(test)]
#[test]
fn trim_param_joins_lobe_fallback_with_an_existing_warning() {
    use vectorcraft_render::effects::stroke::note_lobe_fallback;

    let params = json!({"trimInnerStrokeLobes": true});
    let expected = json!({"ids": [1], "warning": format!("Existing warning; {LOBE_FALLBACK_WARNING}")});
    for forward_warning in [false, true] {
        let mut s = Session::new();
        let result = with_trim_inner_lobes(false, || {
            with_trim_param(&mut s, &params, "object.expand", |s| {
                let outlined = with_trim_param(s, &json!({}), "object.path.outlineStroke", |_| {
                    assert!(trims_inner_lobes());
                    note_lobe_fallback();
                    Ok(json!({"ids": [1], "warning": "Existing warning"}))
                })?;
                assert_eq!(outlined, expected);
                if forward_warning { Ok(outlined) } else { Ok(json!({"ids": [1], "warning": "Existing warning"})) }
            })
        })
        .unwrap();
        assert_eq!(result, expected);
    }
}

/// Most neighboring shapes [`unite_in_runs`] unites in one sweep once the whole stack is too
/// complex for one.
const UNITE_RUN: usize = 64;

/// Precision for each run's union and for preparing Unite operands, in points.
/// A thousandth of the smallest Pathfinder Options › Precision.
const UNITE_RUN_PRECISION: f64 = 0.000_001;

/// Twice the Boolean sweep tolerance at document scale. Keep nearly coincident edges together.
const UNITE_SWEEP_GAP: f64 = 0.000_002;

/// The union of `paths` (back to front), refit to `precision`. If one sweep exceeds its budget,
/// finalize spatially separated bands independently. Batch the paths within any over-budget band
/// so that overlapping details can still join before the final refit.
fn unite_in_runs(paths: &[(&PathData, FillRule)], precision: f64) -> std::result::Result<PathData, po::PathOpsError> {
    match unite_sweep(paths, precision) {
        Err(po::PathOpsError::TooComplex) => unite_batches(paths, precision),
        united => united,
    }
}

fn unite_sweep(paths: &[(&PathData, FillRule)], precision: f64) -> std::result::Result<PathData, po::PathOpsError> {
    match po::try_unite_all_with(paths, precision) {
        Err(po::PathOpsError::TooComplex) => {}
        united => return united,
    }
    unite_split(paths, precision, None, true)
}

fn unite_split(
    paths: &[(&PathData, FillRule)],
    precision: f64,
    previous: Option<Affine>,
    retry_local: bool,
) -> std::result::Result<PathData, po::PathOpsError> {
    if previous != Some(Affine::IDENTITY) {
        match unite_along_axes(paths, precision, Affine::IDENTITY, retry_local) {
            Err(po::PathOpsError::TooComplex) => {}
            united => return united,
        }
    }
    let axes = unite_slanted_axes(paths).filter(|axes| Some(*axes) != previous).ok_or(po::PathOpsError::TooComplex)?;
    unite_along_axes(paths, precision, axes, retry_local)
}

fn unite_slanted_axes(paths: &[(&PathData, FillRule)]) -> Option<Affine> {
    // Long parallel contours can have overlapping canvas bounds even when there is a clear
    // gap across their edges. Use the longest chord as a candidate direction for a second split.
    paths
        .iter()
        .flat_map(|(path, _)| &path.subpaths)
        .flat_map(|sub| sub.anchors.iter().zip(sub.anchors.iter().skip(1).chain(sub.anchors.first())))
        .map(|(a, b)| b.p - a.p)
        .filter(|v| v.is_finite())
        .max_by(|a, b| a.hypot2().total_cmp(&b.hypot2()))
        .filter(|v| v.x != 0.0 && v.y != 0.0)
        .map(|direction| Affine::rotate(-direction.atan2()))
}

fn unite_along_axes(
    paths: &[(&PathData, FillRule)],
    precision: f64,
    axes: Affine,
    retry_local: bool,
) -> std::result::Result<PathData, po::PathOpsError> {
    let mut contours = unite_contours(paths, axes);
    // Try well-separated bands first, then allow narrow gaps if the refitted bands stay apart.
    let gap = (2.0 * precision).max(UNITE_SWEEP_GAP);
    match unite_separated(paths, &mut contours, precision, gap, axes, retry_local) {
        Err(po::PathOpsError::TooComplex) if gap > UNITE_SWEEP_GAP => {
            unite_separated(paths, &mut contours, precision, UNITE_SWEEP_GAP, axes, retry_local)
        }
        united => united,
    }
}

fn unite_separated(
    paths: &[(&PathData, FillRule)],
    contours: &mut [UniteContour],
    precision: f64,
    gap: f64,
    axes: Affine,
    retry_local: bool,
) -> std::result::Result<PathData, po::PathOpsError> {
    let bands = unite_bands(contours, |c| c.bounds, gap);
    if bands.len() < 2 {
        return Err(po::PathOpsError::TooComplex);
    }
    let mut results = Vec::new();
    for band in bands {
        band.sort_unstable_by_key(|c| (c.operand, c.subpath));
        // Keep each operand's contours together within the band so its fill rule still applies.
        let parts: Vec<_> = band
            .chunk_by(|a, b| a.operand == b.operand)
            .map(|contours| {
                let (path, rule) = paths[contours[0].operand];
                (PathData::new(contours.iter().map(|c| path.subpaths[c.subpath].clone()).collect()), rule)
            })
            .collect();
        let refs: Vec<_> = parts.iter().map(|(path, rule)| (path, *rule)).collect();
        let united = unite_band(&refs, precision, axes, retry_local)?;
        if !united.is_empty() {
            results.push(united);
        }
    }
    // A refit can move a curve. Join the NonZero contours only if their new control bounds
    // still separate the bands, so no contours from different bands touch, overlap or nest.
    let mut bounds: Vec<_> =
        results.iter().filter_map(|path| path.subpaths.iter().filter_map(|sub| unite_control_bounds(sub, axes)).reduce(|a, b| a.union(b))).collect();
    if bounds.len() != results.len() || (bounds.len() > 1 && unite_bands(&mut bounds, |r| *r, UNITE_SWEEP_GAP).len() != results.len()) {
        return Err(po::PathOpsError::TooComplex);
    }
    Ok(PathData::new(results.into_iter().flat_map(|path| path.subpaths).collect()))
}

fn unite_band(paths: &[(&PathData, FillRule)], precision: f64, axes: Affine, retry_local: bool) -> std::result::Result<PathData, po::PathOpsError> {
    match po::try_unite_all_with(paths, precision) {
        Err(po::PathOpsError::TooComplex) => {}
        united => return united,
    }
    // A distant contour can dictate the global slant. Let this band choose its own direction
    // once before batching, which cannot help when the band belongs to a single operand.
    if retry_local {
        match unite_split(paths, precision, Some(axes), false) {
            Err(po::PathOpsError::TooComplex) => {}
            united => return united,
        }
    }
    unite_batches(paths, precision)
}

#[derive(Clone, Copy)]
struct UniteContour {
    operand: usize,
    subpath: usize,
    bounds: Rect,
}

/// Control bounds include the curves and their implicit closing edges.
fn unite_contours(paths: &[(&PathData, FillRule)], axes: Affine) -> Vec<UniteContour> {
    paths
        .iter()
        .enumerate()
        .flat_map(|(i, (path, _))| {
            path.subpaths
                .iter()
                .enumerate()
                .filter_map(move |(j, sub)| unite_control_bounds(sub, axes).map(|bounds| UniteContour { operand: i, subpath: j, bounds }))
        })
        .collect()
}

/// Split the projections on the first axis, then on the second within each band.
fn unite_bands<T>(bounds: &mut [T], rect: fn(&T) -> Rect, gap: f64) -> Vec<&mut [T]> {
    if bounds.iter().any(|c| !rect(c).is_finite()) {
        return Vec::new();
    }
    let mut bands = Vec::new();
    for x_band in split_unite_bands(bounds, move |c| (rect(c).x0, rect(c).x1), gap) {
        bands.extend(split_unite_bands(x_band, move |c| (rect(c).y0, rect(c).y1), gap));
    }
    bands
}

fn split_unite_bands<T>(bounds: &mut [T], project: impl Fn(&T) -> (f64, f64), gap: f64) -> impl Iterator<Item = &mut [T]> {
    bounds.sort_unstable_by(|a, b| project(a).0.total_cmp(&project(b).0));
    let mut end = f64::NEG_INFINITY;
    bounds.chunk_by_mut(move |a, b| {
        end = end.max(project(a).1);
        let connected = project(b).0 <= end + gap;
        if !connected {
            end = f64::NEG_INFINITY;
        }
        connected
    })
}

/// Unite at most [`UNITE_RUN`] neighboring paths per run (half the paths for a shorter stack).
/// Refit the runs finely, and retry at the requested precision while the input count shrinks.
fn unite_batches(paths: &[(&PathData, FillRule)], precision: f64) -> std::result::Result<PathData, po::PathOpsError> {
    if paths.len() < 2 {
        return Err(po::PathOpsError::TooComplex);
    }
    let run = paths.len().div_ceil(2).min(UNITE_RUN);
    let runs = paths.chunks(run).map(|r| unite_in_runs(r, UNITE_RUN_PRECISION)).collect::<std::result::Result<Vec<_>, _>>()?;
    let refs: Vec<(&PathData, FillRule)> = runs.iter().filter(|p| !p.is_empty()).map(|p| (p, FillRule::NonZero)).collect();
    if refs.len() < paths.len() { unite_in_runs(&refs, precision) } else { unite_sweep(&refs, precision) }
}

/// A nested mask may be discarded early only when its own probe succeeds and gives no area.
fn unite_clip_visible(path: &PathData, rule: FillRule, precision: f64) -> bool {
    !unite_in_runs(&[(path, rule)], precision).is_ok_and(|visible| visible.is_empty())
}

/// The final outline's contours, split at the median center along the widest axis.
struct UniteContourIndex {
    bounds: Rect,
    entry: UniteContourEntry,
}

enum UniteContourEntry {
    Contour(UniteContour),
    Branch(Box<[UniteContourIndex; 2]>),
}

impl UniteContourIndex {
    fn new(contours: &mut [UniteContour]) -> Option<Self> {
        match contours {
            [] => None,
            [contour] => Some(Self { bounds: contour.bounds, entry: UniteContourEntry::Contour(*contour) }),
            _ => {
                let first = contours[0].bounds.center();
                let centers = contours[1..].iter().fold(Rect::from_points(first, first), |r, c| r.union_pt(c.bounds.center()));
                let center = |c: &UniteContour| {
                    let p = c.bounds.center();
                    if centers.width() >= centers.height() { p.x } else { p.y }
                };
                let mid = contours.len() / 2;
                contours.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
                let (left, right) = contours.split_at_mut(mid);
                let left = Self::new(left)?;
                let right = Self::new(right)?;
                Some(Self { bounds: left.bounds.union(right.bounds), entry: UniteContourEntry::Branch(Box::new([left, right])) })
            }
        }
    }

    fn query(&self, intersects: &mut impl FnMut(Rect) -> bool, nearby: &mut Vec<UniteContour>) {
        if !intersects(self.bounds) {
            return;
        }
        match &self.entry {
            UniteContourEntry::Contour(contour) => nearby.push(*contour),
            UniteContourEntry::Branch(children) => {
                for child in children.iter() {
                    child.query(intersects, nearby);
                }
            }
        }
    }
}

fn unite_overlap_bands(
    path: &PathData,
    rule: FillRule,
    result: &PathData,
    axes: Affine,
    mut contours: Vec<UniteContour>,
) -> std::result::Result<bool, po::PathOpsError> {
    let mut unresolved = None;
    for band in unite_bands(&mut contours, |contour| contour.bounds, UNITE_SWEEP_GAP) {
        let Some(bounds) = band.iter().map(|contour| contour.bounds).reduce(|a, b| a.union(b)) else { continue };
        // Keep enclosing contours and holes together wherever they can affect the overlap.
        let nearby = PathData::new(
            path.subpaths
                .iter()
                .filter(|sub| unite_control_bounds(sub, axes).is_some_and(|b| !b.intersect(bounds).is_zero_area()))
                .cloned()
                .collect(),
        );
        if nearby.is_empty() {
            continue;
        }
        let result = PathData::new(band.iter().map(|contour| result.subpaths[contour.subpath].clone()).collect());
        let overlap = po::try_boolean(&nearby, rule, &result, FillRule::NonZero, BoolOp::Intersect, UNITE_RUN_PRECISION).map(|p| !p.is_empty());
        let overlap = match overlap {
            Err(po::PathOpsError::TooComplex) if axes == Affine::IDENTITY => unite_overlap_slanted(&nearby, rule, &result),
            overlap => overlap,
        };
        // A successful overlap in any band settles the question. An empty band cannot clear an earlier error.
        match overlap {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                unresolved.get_or_insert(error);
            }
        }
    }
    unresolved.map_or(Ok(false), Err)
}

fn unite_overlap_slanted(path: &PathData, rule: FillRule, result: &PathData) -> std::result::Result<bool, po::PathOpsError> {
    let axes = unite_slanted_axes(&[(result, FillRule::NonZero)]).ok_or(po::PathOpsError::TooComplex)?;
    let Some(bounds) = path.subpaths.iter().filter_map(|sub| unite_control_bounds(sub, axes)).reduce(|a, b| a.union(b)) else { return Ok(false) };
    let mut contours = unite_contours(&[(result, FillRule::NonZero)], axes);
    contours.retain(|c| !c.bounds.intersect(bounds).is_zero_area());
    unite_overlap_bands(path, rule, result, axes, contours)
}

struct UniteSource<'a> {
    node: &'a Node,
    name: Option<&'a str>,
    clipped: Option<(PathData, FillRule)>,
}

struct UniteOutline<'a> {
    path: &'a PathData,
    contours: OnceCell<Option<UniteContourIndex>>,
}

impl UniteOutline<'_> {
    fn contributes(&self, source: &UniteSource<'_>) -> std::result::Result<bool, po::PathOpsError> {
        let Some((path, rule)) = &source.clipped else { return Ok(true) };
        let Some(bounds) = path_outline::control_bounds(path) else { return Ok(false) };
        let index = self.contours.get_or_init(|| UniteContourIndex::new(&mut unite_contours(&[(self.path, FillRule::NonZero)], Affine::IDENTITY)));
        let mut nearby = Vec::new();
        if let Some(index) = index {
            index.query(&mut |b| !b.intersect(bounds).is_zero_area(), &mut nearby);
        }
        unite_overlap_bands(path, *rule, self.path, Affine::IDENTITY, nearby)
    }
}

/// Mean width (2 × area / perimeter) is at most the shorter span. By the isoperimetric
/// inequality it is also at most sqrt(area / π), with the bounding rectangle limiting area.
fn unite_bounds_below_precision(bounds: Rect, precision: f64) -> bool {
    bounds.width().min(bounds.height()) < precision || bounds.area() < std::f64::consts::PI * precision * precision
}

/// Small nested masks can hide expensive leaves. Discard a separated band before clipping if
/// the masks disappear at the selected precision and any contour in the band would disappear too.
/// Use bounds before refitting, with room for the outlines to move.
fn discard_isolated_unite_clips(prepared: &mut [(&Node, Vec<ClippedLeaf>)], precision: f64, mut visible: impl FnMut(&Clip, f64) -> bool) {
    if !prepared.iter().flat_map(|(_, leaves)| leaves).any(|(_, clip)| clip.as_ref().is_some_and(|c| c.is_subprecision_nested(precision))) {
        return;
    }
    let mut bounds: Vec<_> = prepared
        .iter_mut()
        .flat_map(|(_, leaves)| leaves)
        .filter_map(|(leaf, clip)| {
            let (path, _) = node_path(leaf)?;
            let art = path_outline::control_bounds(&path)?;
            let visible = match clip {
                Some(region) => art.intersect(path_outline::control_bounds(&region.path)?),
                None => art,
            };
            Some((clip, visible))
        })
        .collect();
    let empty = Arc::new(Clip::empty());
    // Each Arc identifies one nested region, even when it supplies leaves in several bands.
    let mut disappears = HashMap::new();
    for band in unite_bands(&mut bounds, |(_, rect)| *rect, 2.0 * precision) {
        let Some(region) = band.iter().map(|(_, rect)| *rect).reduce(|a, b| a.union(b)) else { continue };
        if unite_bounds_below_precision(region, precision)
            && band.iter().all(|(clip, _)| {
                clip.as_ref().is_some_and(|c| {
                    *disappears.entry(Arc::as_ptr(c)).or_insert_with(|| c.is_subprecision_nested(precision) && !visible(c, precision))
                })
            })
        {
            for (clip, _) in band {
                **clip = Some(Arc::clone(&empty));
            }
        }
    }
}

/// Runs `op` on the selection. A step that shares the name of the operation's Pathfinder effect
/// (Outline, Divide, Minus Back…) keeps that effect's id, so History names it as the effect.
fn run_pf(s: &mut Session, p: &Value, op: PathfinderOp) -> Result<Value> {
    let name = pf_id(op);
    with_trim_param(s, p, &format!("object.pathfinder.{name}"), |s| s.edit_effect(&format!("pathfinder.{name}"), |s| apply_pf(s, p, op)))
}

/// Whether `id` is the boundary of the Repeater that holds it.
fn is_repeater_boundary(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(r) if r.boundary().is_some_and(|b| b.id == id)))
}

/// For a Shape Mode (`shape_mode`), give the leaves of `id`, a member of a Repeater boundary
/// compound, the compound's fill rule, which is the rule the boundary draws them with.
fn use_boundary_rule(d: &Document, id: NodeId, shape_mode: bool, leaves: &mut [ClippedLeaf]) {
    if !shape_mode {
        return;
    }
    let Some(parent) = d.parent_of(id).filter(|parent| is_repeater_boundary(d, *parent)) else { return };
    let Some(NodeKind::Compound { rule, .. }) = d.node(parent).map(|n| &n.kind) else { return };
    for (leaf, _) in leaves {
        if let NodeKind::Path { rule: leaf_rule, .. } = &mut leaf.kind {
            *leaf_rule = *rule;
        }
    }
}

/// Keep Repeater boundary operations inside one compound, and keep a partial NonZero
/// replacement from changing the contribution of an untouched member.
fn check_compound_members(d: &Document, roots: &[NodeId], destination: Option<NodeId>, label: &str) -> Result<()> {
    let selected: BTreeSet<_> = roots.iter().copied().collect();
    let parents: BTreeSet<_> = roots.iter().map(|id| d.parent_of(*id)).collect();
    for id in parents.iter().flatten().copied() {
        let Some(NodeKind::Compound { children, rule }) = d.node(id).map(|n| &n.kind) else { continue };
        if parents.len() > 1 && is_repeater_boundary(d, id) {
            return Err(EngineError::Other(format!("{label}: select only members of the same Repeater boundary")));
        }
        if *rule == FillRule::NonZero && Some(id) == destination && children.iter().any(|c| c.path_data().is_some() && !selected.contains(&c.id)) {
            return Err(EngineError::Other(format!("{label}: select all paths in the compound boundary")));
        }
    }
    Ok(())
}

fn shape_mode_node(d: &mut Document, path: PathData, into_compound: bool) -> Node {
    if into_compound {
        // A compound reads the path data of its direct members, so keep all contours in one path.
        Node::path(d.alloc_id(), path, Appearance::default())
    } else {
        shape_node(d, path, None)
    }
}

fn shape_mode_into_compound(d: &Document, roots: &[NodeId], label: &str) -> Result<bool> {
    let parent = roots.last().and_then(|id| d.parent_of(*id));
    check_compound_members(d, roots, parent, label)?;
    Ok(parent.and_then(|id| d.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })))
}

/// Why the selection's `leaves` give a Pathfinder operation no shape: clipping masks hide them,
/// their effects leave nothing, or there are none it can take.
fn no_shapes_error<'a>(label: &str, leaves: impl Iterator<Item = &'a ClippedLeaf>) -> EngineError {
    let mut removed = false;
    for (leaf, clip) in leaves {
        if is_empty_operand(leaf) {
            removed = true;
        } else if clip.is_some() {
            return EngineError::Other(format!("{label}: the clipping masks hide the selected art"));
        }
    }
    if removed {
        return EngineError::Other(format!("{label}: the effects of the selected art leave nothing"));
    }
    EngineError::Other(format!("{label}: select paths, compound paths, groups or text"))
}

/// The warning of Unite, Exclude and Merge when the search for thin gaps between the shapes ([`close_gaps`])
/// stops at its limit.
const THIN_GAPS_LEFT_WARNING: &str = "the shapes have too many edges to close thin gaps between them; select fewer objects to close the gaps";

/// The warning when an edit uses geometry from an incomplete effect.
pub const INCOMPLETE_EFFECT_WARNING: &str = "a geometry effect could not be applied in full";

/// The warning of Merge when it cannot tell which of the shapes each new shape shows ([`operands::merged_from`]).
const GRADIENTS_MOVED_WARNING: &str =
    "the shapes are too complex to keep their gradients in place, so these fit the merged shapes; merge fewer objects to keep them in place";

/// Take the shapes of `n` as the canvas shows them, and report whether an effect was left incomplete.
fn take_pf_operand(operands: &mut Operands<'_>, n: &Node) -> Result<bool> {
    let (taken, incomplete) = operands.take_as_drawn(n);
    if incomplete {
        note_incomplete_effect();
    }
    taken.map(|()| incomplete)
}

/// `paths` with those that `moved` has by their index in place of the drawn ones.
fn with_moved<'a>(mut paths: Vec<(&'a PathData, FillRule)>, moved: &'a [(usize, PathData)]) -> Vec<(&'a PathData, FillRule)> {
    for (i, path) in moved {
        if let Some(slot) = paths.get_mut(*i) {
            slot.0 = path;
        }
    }
    paths
}

/// What a shape gives the pieces that an operation of the panel leaves of it.
#[derive(Clone, PartialEq)]
struct Look {
    style: Style,
    /// Where the shape shows the gradients of `style` that have no place. `None` without such gradients, and in
    /// a shape mode, which makes one new shape for them to fit.
    shown: Option<ShownGradients>,
}

impl Look {
    /// That of shape `source`, which takes part in `op` as `path`. Trim, Merge and Crop remove any strokes (and
    /// Merge then merges by fill alone), as the public Pathfinder documentation describes.
    fn of(d: &Document, source: &Node, path: &PathData, op: PathfinderOp, shape_mode: bool) -> Self {
        let keep = |items: &mut Vec<AppearanceItem>| {
            if matches!(op, PathfinderOp::Trim | PathfinderOp::Merge | PathfinderOp::Crop) {
                items.retain(|i| !matches!(i, AppearanceItem::Stroke(_)));
            }
        };
        let mut style = style_of(source);
        keep(&mut style.appearance.items);
        let of_type = take_fitted(&mut style);
        if shape_mode || !style.appearance.has_unplaced_gradient() {
            return Look { style, shown: None };
        }
        let fit_bounds = of_type.is_none() && !matches!(source.kind, NodeKind::Text(_));
        let mut placed = of_type.unwrap_or_else(|| placed_style_of(d, source).appearance);
        keep(&mut placed.items);
        let shown = path.bounds().map(|bounds| ShownGradients { bounds, placed, fit_bounds });
        Look { style, shown }
    }

    /// Where the shape shows its gradients, as the bits of four numbers: the box of a shape with [`Self::shown`], or
    /// the start and end of the first gradient that has a place. `None` without either. The box does not count for
    /// Merge (`merges`), which goes by the style alone. This is the same for all looks of one key.
    fn gradient_place(&self, merges: bool) -> Option<[u64; 4]> {
        let ends = |i: &AppearanceItem| match i.paint() {
            Paint::Gradient(g) => g.geom.map(|g| [g.start.x, g.start.y, g.end.x, g.end.y]),
            _ => None,
        };
        let fitted = self.shown.as_ref().filter(|_| !merges).map(|s| [s.bounds.x0, s.bounds.y0, s.bounds.x1, s.bounds.y1]);
        let place = fitted.or_else(|| self.style.appearance.items.iter().find_map(ends))?;
        // Adding 0 makes a negative zero positive.
        Some(place.map(|v| (v + 0.0).to_bits()))
    }
}

/// The looks of the shapes that take part in an operation of the panel, and the keys of these shapes.
#[derive(Default)]
struct Looks {
    /// The key of a shape is the place of its look here.
    all: Vec<Look>,
    /// The places in `all` that are the key of a shape, by the [`Look::gradient_place`] of the look there.
    keys: HashMap<Option<[u64; 4]>, Vec<usize>>,
}

impl Looks {
    /// Adds a shape with `look` and gives its key, which is that of the first shape with the same look. Merge
    /// (`merges`) joins the shapes of one key. For it, the same style is enough, and each shape has its own look at
    /// its own place in `all`.
    fn add(&mut self, look: Look, merges: bool) -> usize {
        let keys = self.keys.entry(look.gradient_place(merges)).or_default();
        let alike = |key: &usize| self.all.get(*key).is_some_and(|x| x.style == look.style && (merges || x.shown == look.shown));
        let found = keys.iter().copied().find(alike);
        let key = found.unwrap_or(self.all.len());
        if found.is_none() {
            keys.push(key);
        }
        if merges || found.is_none() {
            self.all.push(look);
        }
        key
    }
}

/// A look is compared only with those that show a gradient in the same place. Shapes with one gradient in one place
/// have one key, and for Merge so do all shapes that one gradient fits.
#[cfg(test)]
#[test]
fn looks_with_a_gradient_in_different_places_are_not_compared() {
    use vectorcraft_color::GradientPaint;

    let d = Document::new(200.0, 200.0);
    // The keys of five shapes, the last two where others are, and the most looks that one of them is compared with.
    let keys = |op: PathfinderOp, placed: bool| {
        let mut looks = Looks::default();
        let key = |x: f64| {
            let place = Rect::new(x, 0.0, x + 10.0, 10.0);
            let mut gradient = GradientPaint::new(Default::default());
            if placed {
                gradient.pin(place);
            }
            let path = craft_geom::shapes::rectangle(place);
            let source = Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::Gradient(Box::new(gradient)), Paint::None, 0.0));
            looks.add(Look::of(&d, &source, &path, op, false), op == PathfinderOp::Merge)
        };
        let keys = [0.0, 20.0, 40.0, 20.0, -0.0].map(key);
        (keys, looks.keys.values().map(Vec::len).max())
    };
    let apart = ([0, 1, 2, 1, 0], Some(1));
    assert_eq!(keys(PathfinderOp::Divide, false), apart);
    assert_eq!(keys(PathfinderOp::Divide, true), apart);
    assert_eq!(keys(PathfinderOp::Merge, true), apart);
    assert_eq!(keys(PathfinderOp::Merge, false), ([0; 5], Some(1)));
}

/// The objects for `results`, what `op` with `precision` leaves of the shapes with `looks`, the key of each being the
/// place of its look there. `joined` has the keys that several shapes share, and `merged` the places of the shapes
/// that show in each result, which is left empty when none of these has a gradient that fits it. Without these places
/// the gradients fit the results, and [`GRADIENTS_MOVED_WARNING`] says so.
fn piece_nodes(
    d: &mut Document,
    op: PathfinderOp,
    results: Vec<po::Shape>,
    looks: &[Look],
    (joined, merged): (&HashSet<u64>, std::result::Result<Vec<Vec<usize>>, po::PathOpsError>),
    precision: f64,
) -> (Vec<Arc<Node>>, Option<&'static str>) {
    let warning = merged.is_err().then_some(GRADIENTS_MOVED_WARNING);
    let merged = merged.unwrap_or_default();
    let mut nodes = vec![];
    for (at, r) in results.into_iter().enumerate() {
        let Some(look) = looks.get(r.key as usize).filter(|_| !r.path.is_empty()) else { continue };
        let edge = op == PathfinderOp::Outline;
        let shown: Vec<&ShownGradients> = if joined.contains(&r.key) {
            merged.get(at).into_iter().flatten().filter_map(|i| looks.get(*i)?.shown.as_ref()).collect()
        } else {
            look.shown.iter().collect()
        };
        let appearance = piece_look(Some(&*d), &look.style.appearance, &shown, &r.path, edge, precision).into_owned();
        let style = Style { appearance, opacity: look.style.opacity, blend: look.style.blend };
        let mut n = shape_node_styled(d, r.path, &style);
        if edge {
            // Outline: open edges stroked with the face's former fill.
            let fill = style.appearance.fill_paint();
            let paint = if fill.is_none() { style.appearance.stroke_paint() } else { fill };
            n.appearance = Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(paint, 1.0))], ..Default::default() }.into();
        }
        nodes.push(Arc::new(n));
    }
    (nodes, warning)
}

/// A piece of two shapes shows their gradient across both. When the shapes that show in it are not known, the
/// gradient fits the piece, and a warning says so.
#[cfg(test)]
#[test]
fn a_piece_of_unknown_shapes_has_a_gradient_that_fits_it() {
    use vectorcraft_color::GradientPaint;

    let gradient = GradientPaint::new(Default::default());
    let mut across = gradient.clone();
    across.pin(Rect::new(0.0, 0.0, 100.0, 60.0));
    let [gradient, across] = [gradient, across].map(|g| Paint::Gradient(Box::new(g)));
    let mut d = Document::new(200.0, 200.0);
    let looks = [0.0, 50.0].map(|x| {
        let path = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 60.0));
        let source = Node::path(NodeId(1), path.clone(), Appearance::basic(gradient.clone(), Paint::None, 0.0));
        Look::of(&d, &source, &path, PathfinderOp::Merge, false)
    });
    let piece = po::Shape::new(craft_geom::shapes::rectangle(Rect::new(20.0, 0.0, 100.0, 60.0)), FillRule::NonZero, 0);
    let mut made = |merged| {
        let (nodes, warning) = piece_nodes(&mut d, PathfinderOp::Merge, vec![piece.clone()], &looks, (&HashSet::from([0]), merged), 0.01);
        (nodes.iter().map(|n| n.appearance.fill_paint()).collect::<Vec<_>>(), warning)
    };
    assert_eq!(made(Ok(vec![vec![0, 1]])), (vec![across], None));
    assert_eq!(made(Err(po::PathOpsError::TooComplex)), (vec![gradient], Some(GRADIENTS_MOVED_WARNING)));
}

fn apply_pf(s: &mut Session, p: &Value, op: PathfinderOp) -> Result<Value> {
    let shape_mode =
        matches!(op, PathfinderOp::Unite | PathfinderOp::MinusFront | PathfinderOp::Intersect | PathfinderOp::Exclude | PathfinderOp::MinusBack);
    let mut roots = if shape_mode { selected_roots_for_pathfinder(s)? } else { selected_roots(s)? };
    if roots.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    leave_out_hidden(&s.doc()?.doc, &mut roots);
    if roots.is_empty() {
        return Err(no_shapes_error(pf_label(op), std::iter::empty()));
    }
    // Keep empty operands where their position changes the result. Intersect gives nothing,
    // Minus Front loses its back object, Minus Back its front one, and Crop its cropping shape.
    let keeps_empty_operands = matches!(op, PathfinderOp::Intersect | PathfinderOp::MinusFront | PathfinderOp::MinusBack | PathfinderOp::Crop);
    let label = pf_label(op);
    let options = pf_options(s, p, &format!("object.pathfinder.{}", pf_id(op)))?;
    // Preserve thin pieces through clipping and group unions so they can join before Unite's final refit.
    let operand_precision = if op == PathfinderOp::Unite { UNITE_RUN_PRECISION } else { options.precision };
    let combine = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<(Vec<NodeId>, [Option<&'static str>; 4])> {
        let before = d.clone();
        let into_compound = shape_mode && shape_mode_into_compound(d, &roots, label)?;
        let mut operands = Operands::new(d, op, operand_precision, shape_mode);
        let mut prepared = Vec::new();
        let mut incomplete_effects = false;
        for id in &roots {
            let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
            if holds_uncombined(d, n, true) {
                return Err(too_complex(label));
            }
            incomplete_effects |= take_pf_operand(&mut operands, n)?;
            let mut leaves = std::mem::take(&mut operands.leaves);
            use_boundary_rule(d, *id, shape_mode, &mut leaves);
            prepared.push((n, leaves));
        }
        let raised = operands.raised;
        if op == PathfinderOp::Unite {
            discard_isolated_unite_clips(&mut prepared, options.precision, |clip, precision| unite_clip_visible(&clip.path, clip.rule, precision));
        }
        // Build the stack (back → front); names are separate from paint/style identity.
        let mut no_area = false;
        let mut gaps_left = false;
        let mut gradients_moved = None;
        let mut looks = Looks::default();
        let merges = op == PathfinderOp::Merge;
        let mut shapes: Vec<po::Shape> = vec![];
        let mut names = vec![];
        let mut woven = vec![];
        let mut unite_sources = Vec::new();
        let mut empty_line_groups = vec![];
        // A clipped object, the empty union of a group or an object whose effects leave nothing
        // can still stand for an operand.
        let mut push = |mut path: PathData,
                        mut rule: FillRule,
                        source: &Node,
                        name: Option<String>,
                        clip: Option<&Clip>,
                        keep_empty: bool,
                        empty_line_group: bool|
         -> Result<()> {
            if path.is_empty() && !(keep_empty && keeps_empty_operands) {
                return Ok(());
            }
            if op == PathfinderOp::Unite {
                // Unite has already clipped these operands and gets its style from a contributing source.
                shapes.push(po::Shape::new(path, rule, 0));
                empty_line_groups.push(empty_line_group);
                return Ok(());
            }
            let look = Look::of(d, source, &path, op, shape_mode);
            let items = &look.style.appearance.items;
            if op == PathfinderOp::Divide && items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none())) {
                close_filled(&mut path, rule);
            }
            if let Some(clip) = clip {
                (path, rule) = clipped(path, rule, clip, op == PathfinderOp::Divide, operand_precision)?;
                if path.is_empty() && !keeps_empty_operands {
                    return Ok(());
                }
            }
            shapes.push(po::Shape::new(path, rule, looks.add(look, merges) as u64));
            names.push(name);
            woven.push(source.extras().woven.clone());
            empty_line_groups.push(empty_line_group);
            Ok(())
        };
        for (n, lv) in &prepared {
            if lv.is_empty() {
                continue;
            }
            let grouped = shape_mode && roots.len() > 1 && lv.len() > 1;
            if grouped || op == PathfinderOp::Unite {
                // Among other objects, a group acts as one shape (the union of its leaves, each
                // where its clip groups show it) with the style of its top leaf that shows.
                // Selected alone, its members are the shapes (#1450).
                let mut parts = vec![];
                let first_source = unite_sources.len();
                for (l, clip) in lv {
                    let Some((p, r)) = node_path(l) else { continue };
                    no_area = no_area || (!grouped && has_open_subpath_without_area(&p, r));
                    let (p, r) = match clip {
                        Some(clip) if op == PathfinderOp::Unite => unite_operand(p, r, clip, operand_precision)?,
                        Some(clip) => clipped(p, r, clip, false, operand_precision)?,
                        None => (p, r),
                    };
                    if !p.is_empty() {
                        if op == PathfinderOp::Unite {
                            unite_sources.push(UniteSource {
                                node: l,
                                name: n.name.as_deref().or(l.name.as_deref()),
                                clipped: clip.as_ref().map(|_| (p.clone(), r)),
                            });
                        }
                        parts.push((l, p, r));
                    }
                }
                let Some((top, ..)) = parts.last() else {
                    // The masks hide the whole group, or its effects leave nothing.
                    if let Some((top, _)) = lv.last() {
                        push(PathData::default(), FillRule::NonZero, top, n.name.clone(), None, true, false)?;
                    }
                    continue;
                };
                if grouped {
                    no_area = no_area || parts.iter().any(|(_, p, r)| has_open_subpath_without_area(p, *r));
                    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(_, p, r)| (p, *r)).collect();
                    // Members that touch are one shape to the final precision, whatever the group is united at.
                    let closed = close_gaps(&refs, joining_precision(op, options.precision));
                    gaps_left = gaps_left || closed.is_err();
                    let refs = with_moved(refs, closed.as_deref().unwrap_or_default());
                    let united = unite_in_runs(&refs, operand_precision).map_err(|e| EngineError::Other(format!("{label}: {e}")))?;
                    let keep_empty = united.is_empty();
                    if keep_empty {
                        unite_sources.truncate(first_source);
                    }
                    let empty_line_group = keep_empty && parts.iter().all(|(_, p, r)| fills_nothing(p, *r) && has_open_subpath_without_area(p, *r));
                    let name = n.name.clone().or_else(|| parts.iter().find_map(|(l, ..)| l.name.clone()));
                    push(united, FillRule::NonZero, top, name, None, keep_empty, empty_line_group)?;
                } else {
                    for (l, p, r) in parts {
                        push(p, r, l, None, None, false, false)?;
                    }
                }
            } else {
                for (l, clip) in lv {
                    if let Some((p, r)) = operand_path(l) {
                        no_area = no_area || (shape_mode && has_open_subpath_without_area(&p, r));
                        let keep_empty = clip.is_some() || is_empty_operand(l);
                        push(p, r, l, n.name.clone().or_else(|| l.name.clone()), clip.as_deref(), keep_empty, false)?;
                    }
                }
            }
        }
        let looks = looks.all;
        let leaves = || prepared.iter().flat_map(|(_, lv)| lv);
        if shapes.is_empty() || leaves().all(|(l, _)| is_empty_operand(l)) {
            return Err(no_shapes_error(label, leaves()));
        }
        if shapes.iter().any(|s| s.path.subpaths.iter().any(|sp| sp.anchors.iter().any(|a| !(a.p.x.is_finite() && a.p.y.is_finite())))) {
            return Err(EngineError::Other("paths contain invalid coordinates".into()));
        }
        gaps_left = close_shape_gaps(op, &mut shapes, options.precision).is_err() || gaps_left;
        let (mut results, warning) = if op == PathfinderOp::Unite {
            let refs: Vec<(&PathData, FillRule)> = shapes.iter().map(|s| (&s.path, s.rule)).collect();
            let united = unite_in_runs(&refs, options.precision).map_err(|e| EngineError::Other(format!("{label}: {e}")))?;
            (vec![po::Shape::new(united, FillRule::NonZero, 0)], None)
        } else {
            operands::pieces(op, &shapes, &woven, &raised, options.precision).map_err(|e| EngineError::Other(format!("{label}: {e}")))?
        };
        if options.remove_unpainted && matches!(op, PathfinderOp::Divide | PathfinderOp::Outline) {
            // Pathfinder Options › Divide and Outline Will Remove Unpainted Artwork: the pieces
            // of objects with no fill (or only hidden ones) go.
            let filled =
                |look: &Look| look.style.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none()));
            results.retain(|r| looks.get(r.key as usize).is_some_and(filled));
        }
        if options.remove_redundant_points {
            for r in &mut results {
                r.path = po::remove_redundant_points(&r.path, options.precision);
            }
        }
        if results.iter().all(|r| r.path.is_empty()) {
            // The other operations, Divide with open paths aside, build one planar map of every
            // shape (closed), which gives no pieces when the shapes are too complex for it.
            if op != PathfinderOp::Unite && !(op == PathfinderOp::Divide && po::has_open_path(&shapes)) {
                let refs: Vec<(&PathData, FillRule)> = shapes.iter().map(|s| (&s.path, s.rule)).collect();
                if let Err(e @ po::PathOpsError::TooComplex) = po::try_boolean_n(&refs, |_| false) {
                    return Err(EngineError::Other(format!("{label}: {e}; select fewer objects")));
                }
            }
            // The lines left the result empty when the other shapes give a result without them, or
            // when nothing else is selected. Groups emptied by precision stay among the others.
            let lines_emptied = no_area && {
                let kept: Vec<po::Shape> = shapes
                    .iter()
                    .zip(&empty_line_groups)
                    .filter(|(s, group)| !**group && (!fills_nothing(&s.path, s.rule) || !has_open_subpath_without_area(&s.path, s.rule)))
                    .map(|(s, _)| s.clone())
                    .collect();
                kept.is_empty() || po::pathfinder_with(op, &kept, options.precision).iter().any(|r| !r.path.is_empty())
            };
            if lines_emptied {
                return Err(EngineError::Other(format!(
                    "{label} produced an empty result: a line or other open path encloses no area; to include it, apply Object › Path › Outline Stroke to it first"
                )));
            }
            return Err(EngineError::Other(format!("{label} produced an empty result")));
        }
        let mut new_node = if op == PathfinderOp::Unite {
            let r = results.into_iter().next().ok_or_else(|| EngineError::Other(format!("{label} produced an empty result")))?;
            // Test clipped leaves against the final outline, including art joined across roots.
            let outline = UniteOutline { path: &r.path, contours: OnceCell::new() };
            let sole_source = unite_sources.len() == 1;
            let contributes = |source| {
                // The sole prepared source supplies the nonempty result.
                if sole_source {
                    return Some(Ok(source));
                }
                outline
                    .contributes(source)
                    .map(|visible| visible.then_some(source))
                    .map_err(|e| EngineError::Other(format!("{label}: cannot determine which clipped objects contribute to the result: {e}")))
                    .transpose()
            };
            let name = unite_sources
                .iter()
                .filter(|source| source.name.is_some())
                .find_map(contributes)
                .transpose()?
                .and_then(|source| source.name)
                .map(str::to_owned);
            let style = unite_sources.iter().rev().find_map(contributes).transpose()?.map(|source| style_of(source.node));
            let mut n = shape_mode_node(d, r.path, into_compound);
            if let Some(style) = style {
                style.apply(&mut n);
            }
            n.name = name;
            n
        } else if shape_mode {
            let r =
                results.into_iter().find(|r| !r.path.is_empty()).ok_or_else(|| EngineError::Other(format!("{label} produced an empty result")))?;
            let look = looks.get(r.key as usize).ok_or_else(|| EngineError::Other(format!("{label}: lost track of a shape's style")))?;
            let mut n = shape_mode_node(d, r.path, into_compound);
            look.style.apply(&mut n);
            n.name = match op {
                // A subtraction keeps its surviving source's identity, even when unnamed.
                PathfinderOp::MinusFront => names.into_iter().next().flatten(),
                PathfinderOp::MinusBack => names.into_iter().next_back().flatten(),
                _ => names.into_iter().flatten().next(),
            };
            n
        } else {
            let shares = |(s, own): (&po::Shape, u64)| (merges && s.key != own).then_some(s.key);
            let joined: HashSet<u64> = shapes.iter().zip(0..).filter_map(shares).collect();
            let merged = if joined.iter().any(|key| looks.get(*key as usize).is_some_and(|look| look.shown.is_some())) {
                operands::merged_from(&shapes, &woven, &raised, options.precision, &results)
            } else {
                Ok(vec![])
            };
            let (children, moved) = piece_nodes(d, op, results, &looks, (&joined, merged), options.precision);
            gradients_moved = moved;
            let gid = d.alloc_id();
            Node::group(gid, children)
        };
        super::object::mark_replacement(d, &roots, &mut new_node);
        note_dropped(super::textwrap::share_wrap(d, &mut new_node, &roots));
        let nid = d.wrap(&roots, |_| new_node)?;
        super::intertwine::fit_freed_wraps(&before, d, [nid])?;
        sel.set([nid]);
        let warnings = [
            warning.or(no_area.then_some(SHAPE_MODE_OPEN_PATH_NO_AREA)),
            gaps_left.then_some(THIN_GAPS_LEFT_WARNING),
            incomplete_effects.then_some(INCOMPLETE_EFFECT_WARNING),
            gradients_moved,
        ];
        Ok((vec![nid], warnings))
    };
    let ((ids, warnings), wrap_dropped) = with_dropped(|| s.edit(label, combine))?;
    let mut out = ids_json(&ids);
    warnings.into_iter().flatten().for_each(|warning| append_warning(&mut out, warning));
    warn_dropped(&mut out, wrap_dropped);
    Ok(out)
}

// ---------- Trap ----------

/// Pathfinder panel › Trap ([`vectorcraft_render::effects::trap`]): the traps between the selected
/// objects' shown shapes ([`trap::TrapArt::scopes`]; hidden ones do not print), as one group of
/// overprinting paths above the topmost selected object, or one inside each group that changes how it
/// draws the shapes it traps ([`trap::TrapArt::put`]).
fn trap(s: &mut Session, p: &Value) -> Result<Value> {
    with_trim_param(s, p, "object.pathfinder.trap", |s| trap_with_trim(s, p))
}

/// [`trap`] using the current trimming setting for the shapes that live effects draw.
fn trap_with_trim(s: &mut Session, p: &Value) -> Result<Value> {
    use vectorcraft_render::effects::trap::{TRAP_LABEL, TrapFailure, TrapOptions};
    const ID: &str = "object.pathfinder.trap";
    let mut q = p.clone();
    if let Some(t) = length_given(p, "thickness", ID)? {
        if !(po::TRAP_MIN_WIDTH..=po::TRAP_MAX_WIDTH).contains(&t) {
            return Err(bad(ID, "thickness must be from 0.01 to 5000 pt"));
        }
        q["thickness"] = json!(t);
    }
    if number_given(p, "heightWidth", ID)?.is_some_and(|v| !(1.0..=1000.0).contains(&v)) {
        return Err(bad(ID, "heightWidth must be from 1 to 1000 %"));
    }
    if number_given(p, "tintReduction", ID)?.is_some_and(|v| !(0.0..=100.0).contains(&v)) {
        return Err(bad(ID, "tintReduction must be from 0 to 100 %"));
    }
    check_switches(p, &["trapsWithProcessColor", "reverseTraps"], ID)?;
    // The effect-only settings stay at their defaults.
    if let Some(o) = q.as_object_mut() {
        o.remove("precision");
        o.remove("removeRedundantPoints");
    }
    let options = TrapOptions::from_params(&q);
    let roots = selected_roots(s)?;
    if roots.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let all_isolated = |st: &crate::DocState, ids: &[NodeId]| ids.iter().all(|id| vectorcraft_tools::in_isolation(&st.doc, st.isolation, *id));
    let inside_isolation = all_isolated(s.doc()?, &roots);
    let ids = s.edit(TRAP_LABEL, |d, sel| {
        // The regions of the clip groups that cut the shapes are checked in [`trap::TrapArt::scopes`].
        if roots.iter().any(|id| d.node(*id).is_some_and(|n| holds_uncombined(d, n, false))) {
            return Err(too_complex(TRAP_LABEL));
        }
        let art = trap::TrapArt::of(d, &roots)?;
        let scopes = art.scopes(d)?;
        if scopes.iter().all(|s| s.sources.is_empty()) && roots.iter().any(|id| d.node(*id).is_some_and(|n| effect_leaves_nothing(d, n))) {
            let label = "Trap";
            return Err(EngineError::Other(format!("{label}: the effects of the selected art leave nothing")));
        }
        if trap::TrapArt::able(&scopes) < 2 {
            return Err(EngineError::Other("Trap: select two or more objects filled with colors, gradients or patterns".into()));
        }
        let made = art.traps(&scopes, &options).map_err(|failure| {
            EngineError::Other(match failure {
                TrapFailure::TooManyPairs => format!(
                    "Trap: more than {} pairs of objects lie close enough to trap, or too many objects share a horizontal range; trap fewer objects at a time",
                    vectorcraft_render::effects::trap::MAX_NEAR_PAIRS
                ),
                TrapFailure::NoAreas => "Trap: the visible areas of the shapes can't be found; trap fewer or simpler objects at a time".into(),
                TrapFailure::Refused(e) => format!("Trap: {e}; trap fewer or simpler objects at a time"),
                TrapFailure::TooManyStops => "Trap: a repeating gradient has too many color stops along the edge; use fewer stops or repeats".into(),
            })
        })?;
        if made.is_empty() {
            return Err(EngineError::Other("Trap: no edges of different colours meet among the selected objects".into()));
        }
        let groups = art.put(d, made)?;
        sel.set(groups.iter().copied());
        Ok(groups)
    })?;
    // Traps that stay out of the isolated group end isolation mode, which would leave them out of reach.
    if inside_isolation && !all_isolated(s.doc()?, &ids) {
        s.doc_mut()?.end_edit_isolation();
    }
    Ok(ids_json(&ids))
}

// ---------- Offset Path ----------

/// Whether `n` is a path or compound path that Offset Path works on, and no guide or clipping path.
fn offset_leaf(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. })
}

fn can_offset_path(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let roots = selected_roots(s).map_err(|err| err.to_string())?;
    let doc = &s.doc().map_err(|err| err.to_string())?.doc;
    if roots.into_iter().filter_map(|id| doc.node(id)).any(|n| has_path_to_offset(n, makes_art_with_others(doc, n))) {
        Ok(())
    } else {
        Err("select paths".into())
    }
}

/// The objects under the selected ones that Offset Path puts new paths directly above.
#[derive(Default)]
struct OffsetTargets<'a> {
    /// In paint order, and none inside another: a path, or a group whose paths' offsets go together
    /// in one new group above it. Each comes with whether it [`makes_art_with_others`].
    targets: Vec<(&'a Node, bool)>,
    /// The groups that new objects go inside, at any depth, and that name separated clipping paint
    /// ([`Node::clip_paint_bounds`]).
    clip_paint_holders: BTreeSet<NodeId>,
}

impl<'a> OffsetTargets<'a> {
    /// Adds `n`, or its members when it is a group that changes how they are drawn
    /// ([`changes_members_look`]) or holds such a group, so that the offsets go inside it. Returns
    /// whether `n` is or holds such a group.
    fn add(&mut self, n: &'a Node) -> bool {
        let NodeKind::Group { children, .. } = &n.kind else {
            self.targets.push((n, false));
            return false;
        };
        let mut inside = changes_members_look(n);
        if offsets_stay_outside(n) {
            self.targets.push((n, false));
            return inside;
        }
        let start = self.targets.len();
        for (_, c) in children.iter().enumerate().filter(|(i, c)| takes_offsets(n, *i, c, false)) {
            inside |= self.add(c);
        }
        if !inside {
            self.targets.truncate(start);
            self.targets.push((n, false));
        } else if n.clip_paint_bounds().is_some() {
            self.clip_paint_holders.insert(n.id);
        }
        inside
    }
}

/// Whether Offset Path works on member `c`, at index `i`, of group `n`: not on a hidden one, nor on a
/// clipping path or the source shapes of a Shaper Group, which are not drawn, nor on the marked copy of
/// a raised member ([`vectorcraft_doc::NodeExtras::raised_copy`]), which adds no shape. It works on a
/// locked one only when `whole`: `n` is, or is in, a group whose members make the art together
/// ([`offsets_stay_outside`]), and a locked member shapes that art too.
fn takes_offsets(n: &Node, i: usize, c: &Node, whole: bool) -> bool {
    let undrawn = n.clipping_path_index().or_else(|| n.extras().shaper.is_some().then_some(0));
    c.visible && (whole || !c.locked) && !c.is_clipping_path() && !c.extras().raised_copy && Some(i) != undrawn
}

/// Whether `n` is a path that Offset Path works on, or a group with one ([`takes_offsets`]). `whole`
/// is whether it is in a group whose members make the art together.
fn has_path_to_offset(n: &Node, whole: bool) -> bool {
    let NodeKind::Group { children, .. } = &n.kind else { return offset_leaf(n) };
    let whole = whole || offsets_stay_outside(n);
    children.iter().enumerate().any(|(i, c)| takes_offsets(n, i, c, whole) && has_path_to_offset(c, whole))
}

/// Does group `n` draw its members otherwise than they would be drawn beside it: through a clipping
/// path or an opacity mask, with opacity, blending or knockout, or with fills, strokes or effects of
/// its own?
fn changes_members_look(n: &Node) -> bool {
    n.clips()
        || n.opacity < 1.0
        || n.blend != BlendMode::Normal
        || n.isolate
        || n.knockout == Knockout::On
        || n.extras().mask.is_some()
        || !n.appearance.items.is_empty()
        || !n.appearance.effects.is_empty()
}

/// Would a path added to group `n` be lost at its next redraw, or change the shape it draws or clips
/// to: live or generated art, a group that is a clipping path, and one with a Pathfinder effect?
fn offsets_stay_outside(n: &Node) -> bool {
    n.is_clipping_path() || holds_live_art(n) || n.extras().generated.is_some() || vectorcraft_render::effects::has_pathfinder(n)
}

/// Is `n` in a group whose members make the art together ([`offsets_stay_outside`]), or is it, or is
/// it in, the clipping path of a clip group ([`Node::clipping_path`])?
fn makes_art_with_others(d: &Document, n: &Node) -> bool {
    let up = d.ancestry(n.id).unwrap_or_default();
    up.windows(2).any(|pair| d.node(pair[0]).is_some_and(|g| offsets_stay_outside(g) || g.clipping_path().is_some_and(|c| c.id == pair[1])))
}

/// Does a Pathfinder operation make what group `n` draws from the paths in it, without the looks of
/// the groups in it: is it a compound shape, or has it a Pathfinder effect that replaces its members
/// ([`vectorcraft_render::effects::replaces_members`])?
pub(super) fn cuts_members(n: &Node) -> bool {
    vectorcraft_render::effects::cuts_members(n)
}

/// Where an object is among the groups that Pathfinder operations take the paths of.
#[derive(Clone, Copy, Default)]
struct PathfinderPlace {
    /// Is it in a group that [`cuts_members`]?
    taken: bool,
    /// Is it in the art of a symbol instance that is in such a group? The operation draws the paths
    /// of that art with the looks of the groups in it. An operation in the art, with none around the
    /// art, takes the paths of its members without them.
    in_instance_art: bool,
    /// Do the objects in that art have the looks of the groups in it before any operation or effect in
    /// the art runs? They do unless a geometry effect on the art, or on a group around it, runs first.
    has_art_looks: bool,
    /// Is it in a group with geometry effects (such as Transform) that is in a group that
    /// [`cuts_members`]? The Pathfinder operations in that group then run first, on their own.
    reshaped: bool,
}

impl PathfinderPlace {
    /// The place of the members of group `g`, which is at this place.
    fn inside(self, g: &Node) -> Self {
        let cuts = cuts_members(g);
        if cuts && self.reshaped && !self.has_art_looks {
            return PathfinderPlace { taken: true, ..Self::default() };
        }
        let art = self.taken && g.extras().instance_art && !g.is_compound_shape();
        let reshaped = self.reshaped || (self.taken && vectorcraft_render::effects::has_geometry(&g.appearance.effects));
        PathfinderPlace {
            taken: self.taken || cuts,
            in_instance_art: self.in_instance_art || art,
            has_art_looks: self.has_art_looks || (art && !reshaped),
            reshaped,
        }
    }

    /// The place of object `id` of `d`.
    fn of(d: &Document, id: NodeId) -> Self {
        let up = d.ancestry(id).unwrap_or_default();
        up.iter().filter(|g| **g != id).filter_map(|g| d.node(*g)).fold(Self::default(), Self::inside)
    }
}

/// A path to offset: its outline and fill rule, and whether it is a compound path.
type OffsetSource = (PathData, FillRule, bool);

/// The offset of an [`OffsetSource`]: `None` for one that is not finite.
type OffsetResult = std::result::Result<Option<PathData>, po::PathOpsError>;

/// The new object to make for one of the [`OffsetTargets`].
enum OffsetPlan {
    /// The offset of the next of the [`OffsetSource`]s, in this style and with this transparency.
    Path(Style, OffsetTransparency),
    Group(OffsetGroup, Vec<OffsetPlan>),
}

/// The transparency settings beside opacity and blend mode that a new object takes from the one it
/// stands for.
#[derive(Default)]
struct OffsetTransparency {
    isolate: bool,
    knockout: Knockout,
    knockout_shape: bool,
    mask: Option<Box<OpacityMask>>,
}

impl OffsetTransparency {
    fn of(n: &Node) -> Self {
        OffsetTransparency { isolate: n.isolate, knockout: n.knockout, knockout_shape: n.knockout_shape, mask: n.extras().mask.clone() }
    }

    /// Gives `n` these settings, with a copy of the opacity mask's art that has ids of its own.
    fn apply(self, d: &mut Document, n: &mut Node) {
        (n.isolate, n.knockout, n.knockout_shape) = (self.isolate, self.knockout, self.knockout_shape);
        if let Some(mut mask) = self.mask {
            mask.art = Arc::new(d.reid_stored(&mask.art));
            n.extras_mut().mask = Some(mask);
        }
    }
}

/// What a new group of offsets takes from the group it stands for.
struct OffsetGroup {
    opacity: f32,
    blend: BlendMode,
    transparency: OffsetTransparency,
    /// The clipping path, for a clip group.
    clip: Option<Arc<Node>>,
    /// Whether the group it stands for is a compound shape.
    compound_shape: bool,
    /// Whether the group it stands for holds the art of a symbol instance
    /// ([`vectorcraft_doc::NodeExtras::instance_art`]).
    instance_art: bool,
}

impl OffsetPlan {
    /// The plan for `n`, whose paths go to `sources`; `None` when it has none to offset. The
    /// members of a group in it that draws them as they are ([`changes_members_look`]) go with
    /// those of the group around it, but the art of a symbol instance stays a group where the looks
    /// of the groups in it can count ([`Self::into_shapes`]). `whole` is as in
    /// [`has_path_to_offset`], and `place` is the place of `n`.
    fn of(n: &Node, whole: bool, place: PathfinderPlace, sources: &mut Vec<OffsetSource>) -> Option<Self> {
        let NodeKind::Group { children, .. } = &n.kind else {
            let (path, rule) = node_path(n).filter(|_| offset_leaf(n))?;
            sources.push((path, rule, matches!(n.kind, NodeKind::Compound { .. })));
            return Some(OffsetPlan::Path(Style::of(n), OffsetTransparency::of(n)));
        };
        let whole = whole || offsets_stay_outside(n);
        let inside = place.inside(n);
        let mut members = vec![];
        for (_, c) in children.iter().enumerate().filter(|(i, c)| takes_offsets(n, *i, c, whole)) {
            match OffsetPlan::of(c, whole, inside, sources) {
                Some(plan) if whole && c.extras().instance_art => members.push(plan),
                // Knockout off matters inside a knockout group, which can be further out.
                Some(OffsetPlan::Group(_, inner)) if !changes_members_look(c) && c.knockout == Knockout::Neutral => members.extend(inner),
                Some(plan) => members.push(plan),
                None => {}
            }
        }
        let group = OffsetGroup {
            opacity: n.opacity,
            blend: n.blend,
            transparency: OffsetTransparency::of(n),
            clip: n.clipping_path().cloned(),
            compound_shape: n.is_compound_shape(),
            instance_art: n.extras().instance_art,
        };
        if cuts_members(n) {
            members = members.into_iter().flat_map(|m| m.into_shapes(inside.in_instance_art)).collect();
            members.iter_mut().for_each(OffsetPlan::clear_transparency);
        }
        if n.is_compound_shape() {
            members.iter_mut().for_each(OffsetPlan::make_opaque);
        }
        (!members.is_empty()).then_some(OffsetPlan::Group(group, members))
    }

    /// The paths and compound shapes in the plan, in order, out of their groups. A Pathfinder
    /// operation draws the paths of a symbol instance's art with the opacity and blend mode of that
    /// art's group and of the groups in it, so the shapes from there take them. `in_instance_art`
    /// is as in [`PathfinderPlace`].
    fn into_shapes(self, in_instance_art: bool) -> Vec<Self> {
        match self {
            OffsetPlan::Group(group, members) if !group.compound_shape => {
                let in_instance_art = in_instance_art || group.instance_art;
                let mut shapes: Vec<_> = members.into_iter().flat_map(|m| m.into_shapes(in_instance_art)).collect();
                if in_instance_art {
                    shapes.iter_mut().for_each(|s| s.draw_in(group.opacity, group.blend));
                }
                shapes
            }
            shape => vec![shape],
        }
    }

    /// The plan for an object that a Pathfinder operation around it takes the paths of
    /// ([`cuts_members`]): a group has no copy of a clipping path, which would be one of those paths.
    /// The new group is not marked as a symbol instance's art, so where it stands for one, its
    /// members take its opacity and blend mode. `in_instance_art` is as in [`Self::into_shapes`].
    fn without_clips(self, in_instance_art: bool) -> Self {
        match self {
            OffsetPlan::Group(mut group, members) if !group.compound_shape => {
                let inside = in_instance_art || group.instance_art;
                let mut members: Vec<_> = members.into_iter().flat_map(|m| m.into_shapes(inside)).collect();
                if group.instance_art {
                    members.iter_mut().for_each(|m| m.draw_in(group.opacity, group.blend));
                    (group.opacity, group.blend) = (1.0, BlendMode::Normal);
                }
                group.clip = None;
                OffsetPlan::Group(group, members)
            }
            shape => shape,
        }
    }

    /// Draws the object as in a group of `opacity` and `blend`: with its opacity multiplied by
    /// `opacity`, and with `blend` when it is not Normal.
    fn draw_in(&mut self, opacity: f32, blend: BlendMode) {
        let (OffsetPlan::Path(Style { opacity: own, blend: mode, .. }, _) | OffsetPlan::Group(OffsetGroup { opacity: own, blend: mode, .. }, _)) =
            self;
        *own *= opacity;
        if blend != BlendMode::Normal {
            *mode = blend;
        }
    }

    /// Takes away the opacity mask, isolated blending and knockout of the object: a Pathfinder
    /// operation around it ([`cuts_members`]) draws its result with the opacity and blend mode of the
    /// paths it takes, and without these.
    fn clear_transparency(&mut self) {
        let (OffsetPlan::Path(_, transparency) | OffsetPlan::Group(OffsetGroup { transparency, .. }, _)) = self;
        *transparency = OffsetTransparency::default();
    }

    /// Takes away the opacity and blending of the object and of those in it: a compound shape is
    /// drawn with its own and not with its members'.
    fn make_opaque(&mut self) {
        match self {
            OffsetPlan::Path(style, _) => (style.opacity, style.blend) = (1.0, BlendMode::Normal),
            OffsetPlan::Group(group, members) => {
                (group.opacity, group.blend) = (1.0, BlendMode::Normal);
                members.iter_mut().for_each(OffsetPlan::make_opaque);
            }
        }
    }

    /// Makes the object from `offsets`, the results for its paths in order; `None` when the offset
    /// leaves nothing of them.
    fn make(self, d: &mut Document, offsets: &mut impl Iterator<Item = Option<OffsetResult>>) -> Result<Option<Node>> {
        let (group, members) = match self {
            OffsetPlan::Path(style, transparency) => {
                return match offsets.next().flatten() {
                    Some(Ok(Some(off))) if !off.is_empty() => {
                        let mut new = shape_node_styled(d, off, &style);
                        transparency.apply(d, &mut new);
                        Ok(Some(new))
                    }
                    Some(Err(po::PathOpsError::TooComplex)) => Err(EngineError::Other("Offset Path: the path is too complex to offset".into())),
                    Some(Err(e)) => Err(EngineError::Other(format!("Offset Path: {e}"))),
                    _ => Ok(None),
                };
            }
            OffsetPlan::Group(group, members) => (group, members),
        };
        let mut made = vec![];
        for plan in members {
            made.extend(plan.make(d, offsets)?.map(Arc::new));
        }
        if made.is_empty() {
            return Ok(None);
        }
        let mut g = Node::group(d.alloc_id(), made);
        (g.opacity, g.blend) = (group.opacity, group.blend);
        group.transparency.apply(d, &mut g);
        if let Some(clip) = group.clip
            && let NodeKind::Group { children, clip: clips } = &mut g.kind
        {
            // The original clipping path keeps drawing its paint; the copy only clips, to the region
            // that the effects of the original and of its fills and strokes give.
            let clip = vectorcraft_render::effects::expanded_clip(&clip).map_or(clip, Arc::new);
            let mut copy = d.reid_with_connectors(&clip);
            clear_paint(&mut copy);
            copy.set_clipping_path(true);
            children.push(Arc::new(copy));
            *clips = true;
        }
        Ok(Some(g))
    }
}

/// Take away the fills and strokes of clipping path `n` and of its members, the colors of its
/// characters and the paint of its type's frame.
fn clear_paint(n: &mut Node) {
    n.appearance.items.clear();
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        clear_paint(Arc::make_mut(c));
    }
}

/// Adds the new object above each separated clipping paint of `holder`, at any depth, to that paint,
/// so that it does not enlarge the bounds the holder's effects measure. `above` gives the new object
/// by the object it is above.
fn add_clip_paint(d: &mut Document, holder: NodeId, above: &HashMap<NodeId, NodeId>) {
    let Some(n) = d.node(holder) else { return };
    let Some(bounds) = n.clip_paint_bounds() else { return };
    let mut paint = vec![];
    n.walk(&mut |c| {
        if let Some(new) = above.get(&c.id)
            && bounds.excludes_node(c)
        {
            paint.push(*new);
        }
    });
    if !paint.is_empty()
        && let Some(bounds) = d.node_mut(holder).and_then(Node::extras_if_any).and_then(|e| e.clip_paint_bounds.as_mut())
    {
        bounds.paint.extend(paint);
    }
}

fn join_param(p: &Value, key: &str, cmd: &str) -> Result<po::Join> {
    match text_param(p, key, cmd)?.map(str::to_ascii_lowercase).as_deref() {
        None | Some("miter") => Ok(po::Join::Miter),
        Some("round") => Ok(po::Join::Round),
        Some("bevel") => Ok(po::Join::Bevel),
        Some(_) => Err(bad(cmd, format!("`{key}` must be one of miter, round, bevel"))),
    }
}

fn offset_path(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.path.offsetPath";
    let delta = length_given(p, "offset", C)?.unwrap_or(10.0);
    if delta.abs() > 1e5 {
        return Err(bad(C, "offset out of range"));
    }
    let join = join_param(p, "joins", C)?;
    let miter = number_given_in(p, "miterLimit", 4.0, MITER_LIMITS, C)?;
    let roots = selected_roots(s)?;
    let ids = s.edit("Offset Path", |d, sel| {
        let mut found = OffsetTargets::default();
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            if makes_art_with_others(d, n) {
                found.targets.push((n, true));
            } else {
                found.add(n);
            }
            // The new object goes beside a selected one, inside the groups around it.
            let around = d.ancestry(n.id).unwrap_or_default();
            let holds_paint = |id: &NodeId| *id != n.id && d.node(*id).is_some_and(|g| g.clip_paint_bounds().is_some());
            found.clip_paint_holders.extend(around.into_iter().filter(holds_paint));
        }
        let OffsetTargets { targets, clip_paint_holders } = found;
        let mut sources = vec![];
        let plan_for = |(n, whole): (&Node, bool)| {
            let place = PathfinderPlace::of(d, n.id);
            let plan = OffsetPlan::of(n, whole, place, &mut sources)?;
            let plan = if whole && place.taken { plan.without_clips(place.in_instance_art) } else { plan };
            Some((n.id, plan))
        };
        let plans: Vec<_> = targets.into_iter().filter_map(plan_for).collect();
        let paths = !sources.is_empty();
        let offset = |(path, rule, compound): &OffsetSource| {
            let offset = if *compound && path.is_closed() {
                po::try_offset_path(&po::normalize(path, *rule), delta, join, miter)
            } else {
                offset_filled(path, *rule, delta, join, miter)
            };
            match offset {
                Ok(p) => Ok(Some(p)),
                Err(po::PathOpsError::NonFinite) => Ok(None),
                Err(e) => Err(e),
            }
        };
        // The offsets are worked out together; the nodes are made here, in selection order, so
        // the ids, the stacking and the first error are those of one path after another.
        let (offsets, _) = ordered_map(&sources, offset_threads(), offset, std::result::Result::is_err);
        let mut offsets = offsets.into_iter();
        let (mut out, mut above) = (vec![], vec![]);
        for (target, plan) in plans {
            let Some(new) = plan.make(d, &mut offsets)? else { continue };
            out.push(new.id);
            above.push((target, vec![new]));
        }
        if out.is_empty() && paths {
            return Err(EngineError::Other("Offset Path: the offset leaves nothing of the selected paths (an inset larger than the shapes)".into()));
        }
        if out.is_empty() {
            return Err(EngineError::Other("Offset Path: select paths".into()));
        }
        let new_above: HashMap<NodeId, NodeId> =
            if clip_paint_holders.is_empty() { HashMap::new() } else { above.iter().filter_map(|(id, new)| Some((*id, new.first()?.id))).collect() };
        d.insert_beside(above, false)?;
        for holder in clip_paint_holders {
            add_clip_paint(d, holder, &new_above);
        }
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(ids_json(&ids))
}

/// The threads [`offset_path`] works on: the logical CPUs, or one on the web.
fn offset_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
    }
}

/// `f` of each of `items`, in their order. The items are split into runs whose sizes differ by
/// at most one, as many as `threads` or the items allow and at least one. This thread works
/// on the first run, and a thread of its own works on each other run (this thread does when that
/// one can't start). Once `stop` accepts a result, the items after it are left out (`None`); every
/// item before the first such result has its result. Returns the results and the number of
/// threads that worked on them.
pub(crate) fn ordered_map<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    f: impl Fn(&T) -> R + Sync,
    stop: impl Fn(&R) -> bool + Sync,
) -> (Vec<Option<R>>, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut out: Vec<Option<R>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    let stopped = AtomicUsize::new(usize::MAX);
    let run = |from: usize, its: &[T], out: &mut [Option<R>]| {
        for (i, (item, slot)) in its.iter().zip(out).enumerate() {
            let at = from + i;
            if at > stopped.load(Ordering::Relaxed) {
                return;
            }
            let r = f(item);
            if stop(&r) {
                stopped.fetch_min(at, Ordering::Relaxed);
            }
            *slot = Some(r);
        }
    };
    let runs = threads.clamp(1, items.len().max(1));
    if runs == 1 {
        run(0, items, &mut out);
        return (out, 1);
    }
    // Run `k` holds the items from `start(k)` up to `start(k + 1)`.
    let start = |k: usize| k * items.len() / runs;
    let mut unstarted = vec![];
    let used = std::thread::scope(|s| {
        let mut rest = out.as_mut_slice();
        let mut first = None;
        let mut used = 1;
        for k in 0..runs {
            let (from, to) = (start(k), start(k + 1));
            let Some((o, tail)) = std::mem::take(&mut rest).split_at_mut_checked(to - from) else { break };
            rest = tail;
            let its = items.get(from..to).unwrap_or_default();
            if k == 0 {
                first = Some((o, its));
                continue;
            }
            let run = &run;
            match std::thread::Builder::new().spawn_scoped(s, move || run(from, its, o)) {
                Ok(_) => used += 1,
                Err(_) => unstarted.push(k),
            }
        }
        if let Some((o, its)) = first {
            run(0, its, o);
        }
        used
    });
    for (from, to) in unstarted.into_iter().map(|k| (start(k), start(k + 1))) {
        if let (Some(o), Some(its)) = (out.get_mut(from..to), items.get(from..to)) {
            run(from, its, o);
        }
    }
    (out, used)
}

/// Whether any segment can paint a butt-capped stroke. Check only used control points:
/// coincident endpoints can still describe a curve, but unused open-end handles cannot.
fn may_paint_butt_stroke(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().any(|sp| {
            (0..sp.segment_count()).any(|i| {
                let c = sp.segment(i);
                c.p0 != c.p3 || c.p0 != c.p1 || c.p0 != c.p2
            })
        }),
        NodeKind::Compound { children, .. } => children.iter().any(|c| may_paint_butt_stroke(c)),
        _ => false,
    }
}

/// Does Outline Stroke have a stroke to turn into art under `n`, outside the dimension subtrees
/// the command will keep? Guides, clipping paths, type and the members of a compound shape at or under `n`
/// are not outlined.
fn has_outlinable_stroke(n: &Node, kept: &[NodeId]) -> bool {
    if kept.contains(&n.id) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. } => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let geometry = std::cell::LazyCell::new(|| may_paint_butt_stroke(n));
            n.appearance.items.iter().any(|i| {
                let AppearanceItem::Stroke(st) = i else { return false };
                // Brushes, arrowheads, profiles and geometry effects can make a point paint.
                outlinable(st)
                    && (st.cap != vectorcraft_doc::LineCap::Butt
                        || st.brush.is_some()
                        || st.start_arrow.is_some()
                        || st.end_arrow.is_some()
                        || st.profile.is_some()
                        || vectorcraft_render::effects::has_geometry(&n.appearance.effects)
                        || vectorcraft_render::effects::has_geometry(&st.effects)
                        || *geometry)
            })
        }
        // A compound shape paints its own strokes and none of its members'.
        NodeKind::Group { .. } if n.is_compound_shape() => {
            !n.is_clipping_path() && n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)))
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| has_outlinable_stroke(c, kept)),
        _ => false,
    }
}

/// Does `object.path.outlineStroke` have a stroke to outline in `st`'s selection? It acts on the
/// selection's roots (a compound path's member stands for its compound, which holds the
/// appearance), excluding the linked dimensions that the command lifts while outlining their art.
pub fn can_outline_stroke(st: &crate::DocState) -> bool {
    let roots = selection_roots(st);
    let kept = super::dimension::with_their_art(&st.doc, &roots);
    roots.into_iter().filter_map(|id| st.doc.node(id)).any(|n| has_outlinable_stroke(n, &kept))
}

/// The error reported when a stroked path's geometry effect could not be applied in full.
const OUTLINE_EFFECT_INCOMPLETE: &str = "Outline Stroke: a geometry effect could not be applied in full";

const NO_STROKED_PATHS: &str = "Outline Stroke: no stroked paths selected";

/// Expand can have no remaining strokes after its earlier stages, or only strokes that stay for the paint
/// of a group around them. Other outline errors must propagate.
pub(super) fn is_no_stroked_paths(e: &EngineError) -> bool {
    matches!(e, EngineError::Other(message) if message == NO_STROKED_PATHS || message == LEFT_AS_THEY_ARE)
}

/// Whether a path of the document keeps its strokes while others are outlined.
pub(crate) type StaysStroked<'a> = &'a mut dyn FnMut(&Document, &Node) -> bool;

/// Outline the strokes of every path under `root` in place: → (the id now standing for `root`,
/// how many paths changed). A path that `stays` picks keeps its strokes. A compound shape with a stroke
/// counts as the path of its area, which takes its place; its members paint nothing themselves, so
/// their strokes stay as they are.
/// Fails when a stroke is too complex to outline or a stroked path's geometry effect could not be
/// applied in full. On error, earlier replacements stay in place. Call this inside an edit that
/// rolls back.
pub(crate) fn outline_strokes_under(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    root: NodeId,
    stays: StaysStroked,
) -> Result<(NodeId, usize)> {
    let mut objects = vec![];
    if let Some(n) = d.node(root) {
        stroked_objects(n, &mut objects);
    }
    replace_objects(d, root, objects, |d, l| {
        let stroked = || l.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
        if matches!(l.kind, NodeKind::Text(_)) || (l.is_compound_shape() && !stroked()) {
            return Ok(None);
        }
        let incomplete = |_| EngineError::Other(OUTLINE_EFFECT_INCOMPLETE.into());
        // The members' effects shape the area.
        let area = if l.is_compound_shape() {
            Some(vectorcraft_render::effects::try_whole_effects(|| compound_shape_path(d, l)).map_err(incomplete)??)
        } else {
            None
        };
        if stays(d, area.as_ref().unwrap_or(l)) {
            return Ok(None);
        }
        vectorcraft_render::effects::try_whole_effects(|| match &area {
            Some(area) => try_outline_compound_shape(d, brushes, l, area),
            None => try_outline_strokes(d, brushes, l),
        })
        .map_err(incomplete)?
    })
}

fn outline_stroke(s: &mut Session, p: &Value) -> Result<Value> {
    let mut faces = KeptFaces::default();
    let result = outline_stroke_except(s, p, &mut |d, l| faces.keeps_strokes(d, l, l.id), &mut vec![]);
    faces.report(result, NO_STROKED_PATHS)
}

/// `object.path.outlineStroke` for the selected paths that `stays` does not pick. `left` gets the paths
/// that keep their strokes because the own paint of a group around them stays, also with an error.
pub(super) fn outline_stroke_except(s: &mut Session, p: &Value, stays: StaysStroked, left: &mut Vec<NodeId>) -> Result<Value> {
    with_trim_param(s, p, "object.path.outlineStroke", |s| outline_selection(s, stays, left))
}

/// Replace the selected strokes with filled outlines using the current trimming setting. `left` as for
/// [`outline_stroke_except`].
fn outline_selection(s: &mut Session, stays: StaysStroked, left: &mut Vec<NodeId>) -> Result<Value> {
    let roots = selected_roots(s)?;
    let (outlined, inks) = noting_inks(|| with_dropped(|| outline_roots(s, &roots, stays, left)));
    let (ids, wrap_dropped) = outlined?;
    // Expand gives the warnings of its strokes with those of its fills.
    note_inks(inks);
    let mut reply = ids_json(&ids);
    report_left_because(&mut reply, left, LEFT_AS_THEY_ARE);
    warn_dropped(&mut reply, wrap_dropped);
    for note in inks.warnings() {
        append_warning(&mut reply, note);
    }
    Ok(reply)
}

/// The paths and compound shapes with strokes to outline in `n` that the own fills or strokes of a group or
/// layer paint. `scope` is what the groups around `n` do to it.
fn painted_strokes(n: &Node, scope: PaintScope, out: &mut Vec<NodeId>) {
    match &n.kind {
        NodeKind::Group { .. } if n.is_compound_shape() => {
            let stroked = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if outlinable(st)));
            if scope.is_painted() && !n.is_clipping_path() && stroked {
                out.push(n.id);
            }
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            if scope.is_painted() && has_outlinable_stroke(n, &[]) {
                out.push(n.id);
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let clip_at = n.clipping_path_index();
            for (i, c) in children.iter().enumerate() {
                painted_strokes(c, scope.member(n, clip_at == Some(i)), out);
            }
        }
        _ => {}
    }
}

/// Make paths of the own fills and strokes of the groups around the strokes to outline under `roots`, which
/// would paint the outlines ([`before_leaving`]). Returns, for each path those reach, whether it keeps its
/// strokes, and the paths that keep them because the paint around them stays. `stays` as for
/// [`outline_strokes_under`].
fn paint_before_outlining(d: &mut Document, roots: &[NodeId], stays: StaysStroked) -> Result<(HashMap<NodeId, bool>, Vec<NodeId>)> {
    let mut painted = vec![];
    for root in roots {
        if let Some(n) = d.node(*root) {
            painted_strokes(n, PaintScope::of(d, *root), &mut painted);
        }
    }
    if painted.is_empty() {
        return Ok((HashMap::new(), painted));
    }
    let limit = vectorcraft_doc::live::max_generated();
    let mut prepared = d.clone();
    let kept = before_leaving(&mut prepared, &painted, limit)?;
    // `stays` counts the paths that it lets go, so it is asked once, and only for those that can.
    let (left, open): (Vec<NodeId>, Vec<NodeId>) = painted.iter().partition(|id| kept.contains(*id));
    let mut keeps: HashMap<NodeId, bool> = open
        .iter()
        .filter_map(|id| {
            let n = d.node(*id)?;
            // `stays` gets the area of a compound shape, as in [`outline_strokes_under`].
            let area = n.is_compound_shape().then(|| compound_shape_path(d, n).ok()).flatten();
            Some((*id, stays(d, area.as_ref().unwrap_or(n))))
        })
        .collect();
    let outlined: Vec<NodeId> = open.iter().copied().filter(|id| keeps.get(id) == Some(&false)).collect();
    if outlined.len() == open.len() {
        *d = prepared;
    } else {
        // The paint around paths that keep their strokes stays.
        before_leaving(d, &outlined, limit)?;
    }
    keeps.extend(left.iter().map(|id| (*id, true)));
    Ok((keeps, left))
}

/// Replace the strokes of `roots` with filled outlines in one undo step, and select the results. `left` as
/// for [`outline_stroke_except`].
fn outline_roots(s: &mut Session, roots: &[NodeId], stays: StaysStroked, left: &mut Vec<NodeId>) -> Result<Vec<NodeId>> {
    let mut outline = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<Vec<NodeId>> {
        let before = d.clone();
        // Outlining the strokes in a graph does not move or scale its plot at the next redraw.
        let graphs = super::graph::graphs_holding(d, roots);
        // A dimension selected with the art it measures keeps its own lines: it is out of the
        // document while the art is outlined.
        let lifted = super::dimension::lift(d, roots);
        let kept = !lifted.is_empty();
        let ended = super::dimension::end_links(d, roots);
        let (keeps, stroked) = paint_before_outlining(d, roots, stays)?;
        *left = stroked;
        let brushes = vectorcraft_brush::library(d);
        let mut new_sel = vec![];
        let mut changed = 0;
        for root in roots {
            let (id, n) = outline_strokes_under(d, &brushes, *root, &mut |d, l| keeps.get(&l.id).copied().unwrap_or_else(|| stays(d, l)))?;
            new_sel.push(id);
            changed += n;
        }
        super::dimension::put_back(d, lifted);
        // A dimension whose source was outlined stays where it was, no longer linked.
        super::dimension::restore_unchanged(&before, d, ended);
        if changed == 0 || (kept && d.layers == before.layers) {
            let why = if left.is_empty() { NO_STROKED_PATHS } else { LEFT_AS_THEY_ARE };
            return Err(EngineError::Other(why.into()));
        }
        super::graph::keep_placed(d, &graphs);
        super::textwrap_results::fit_made_wraps(&before, d, new_sel.iter().copied())?;
        sel.set(new_sel.iter().copied());
        Ok(new_sel)
    };
    // The outline of a stroke counts in the box an envelope maps from.
    s.edit("Outline Stroke", |d, sel| d.keep_envelope_sources(roots, |d| outline(d, sel)))
}

// ---------- Simplify / Add Anchor Points ----------

/// Ids of every plain path node under the selected roots (compound children included).
fn path_ids(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut out = vec![];
    for r in roots {
        if let Some(n) = d.node(*r) {
            n.walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { guide: false, .. }) {
                    out.push(c.id)
                }
            });
        }
    }
    out
}

/// The direct selection a path keeps after an edit of part of it: (its selected anchors, and its
/// selected segments when they were picked as segments). `None` selects the path whole.
type PartSelection = Option<(BTreeSet<AnchorRef>, Option<BTreeSet<SegmentRef>>)>;

/// Replace each path under `roots` ([`path_ids`]) by what `f` makes of it, given its
/// direct-selected anchors and picked segments (none when it is selected whole) and its key anchor:
/// → (their ids, how many anchors they have before and after). A path that `f` would empty or
/// returns unchanged is left as it is, with its live shape and its direct selection; a replaced
/// path loses its live shape and has the direct selection `f` gives it, and the key anchor `f`
/// gives it: where the key anchor's point is in the new path, or `None` when that point is gone.
/// Turned blend keys that hold the replaced paths keep their placement ([`holding`]).
fn edit_paths(
    s: &mut Session,
    roots: &[NodeId],
    label: &str,
    f: impl Fn(&PathData, Option<&BTreeSet<AnchorRef>>, Option<&BTreeSet<SegmentRef>>, Option<AnchorRef>) -> (PathData, PartSelection, Option<AnchorRef>),
) -> Result<(Vec<NodeId>, usize, usize)> {
    let st = s.doc()?;
    let (d, sel) = (&st.doc, &st.selection);
    let ids = path_ids(d, roots);
    if ids.is_empty() {
        return Err(EngineError::Other(format!("{label}: select paths")));
    }
    let (mut before, mut after, mut changed) = (0, 0, vec![]);
    for id in &ids {
        let Some(NodeKind::Path { path, .. }) = d.node(*id).map(|n| &n.kind) else { continue };
        before += path.anchor_count();
        let key = sel.key_anchor.filter(|(k, _)| k == id).map(|(_, r)| r);
        let (np, part, key) = f(path, sel.anchors.get(id), sel.segments.get(id), key);
        if (np.is_empty() && !path.is_empty()) || np == *path {
            after += path.anchor_count();
            continue;
        }
        after += np.anchor_count();
        changed.push((*id, np, part, key));
    }
    // When no path changes, the document and its undo history stay as they are.
    if !changed.is_empty() {
        let changed_ids: Vec<NodeId> = changed.iter().map(|(id, ..)| *id).collect();
        holding(s, changed_ids, |s| {
            s.edit(label, |d, sel| {
                for (id, np, part, key) in changed {
                    if let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
                        // Refit and subdivision change what the old component indexes refer to: the
                        // path is selected whole, or with the part `f` says.
                        sel.anchors.remove(&id);
                        sel.segments.remove(&id);
                        sel.renumber_key_anchor(id, |_| key);
                        if let Some((anchors, segments)) = part.filter(|(a, _)| a.len() < np.anchor_count()) {
                            sel.anchors.insert(id, anchors);
                            if let Some(segments) = segments {
                                sel.segments.insert(id, segments);
                            }
                        }
                        *path = np;
                        *live = None;
                    }
                }
                Ok(())
            })
        })?;
    }
    Ok((ids, before, after))
}

/// The segments of `path` a direct selection picks: the `segments` picked as such, or else every
/// segment with both its anchors among `anchors`. `None` when the path is selected whole, or when
/// no segment of it is selected.
fn selected_segments(
    path: &PathData,
    anchors: Option<&BTreeSet<AnchorRef>>,
    segments: Option<&BTreeSet<SegmentRef>>,
) -> Option<BTreeSet<SegmentRef>> {
    let anchors = anchors?;
    let picked: BTreeSet<SegmentRef> = match segments {
        Some(segs) => segs.iter().copied().filter(|&(si, i)| path.subpaths.get(si).is_some_and(|sp| i < sp.segment_count())).collect(),
        None => path
            .subpaths
            .iter()
            .enumerate()
            .flat_map(|(si, sp)| {
                (0..sp.segment_count())
                    .filter(move |&i| anchors.contains(&(si, i)) && anchors.contains(&(si, (i + 1) % sp.anchors.len())))
                    .map(move |i| (si, i))
            })
            .collect(),
    };
    (!picked.is_empty()).then_some(picked)
}

/// Auto-Simplify's level for the selection: [`po::auto_simplify_level`] for the longer side of the
/// selected objects' bounds. Object › Path › Simplify's slider opens at it, and
/// `object.path.simplify {auto: true}` simplifies at it.
pub fn auto_simplify_level(s: &Session) -> Result<f64> {
    let roots = selected_roots(s)?;
    let size = s.doc()?.doc.bounds_of(&roots, false).map_or(0.0, |b| b.width().max(b.height()));
    Ok(po::auto_simplify_level(size))
}

fn simplify(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.path.simplify";
    let (auto, given_level, given_tolerance) = (switch_or(p, "auto", false, C)?, number_given(p, "level", C)?, length_given(p, "tolerance", C)?);
    if given_tolerance.is_some_and(|t| t < 0.0) {
        return Err(bad(C, "`tolerance` must be 0 or more"));
    }
    if given_level.is_some_and(|l| !(0.0..=100.0).contains(&l)) {
        return Err(bad(C, "`level` must be from 0 to 100"));
    }
    let corner_angle = number_given_in(p, "cornerAngle", 30.0, (0.0, 180.0), C)?;
    let (straight_lines, whole) = (switch_or(p, "straightLines", false, C)?, switch_or(p, "wholePaths", false, C)?);
    // With auto, the slider's level is Auto-Simplify's for the selection's size; otherwise it is the level given.
    let level = if auto {
        Some(auto_simplify_level(s)?)
    } else {
        given_level.map(|l| if l.is_finite() { l.round().clamp(0.0, 100.0) } else { po::SIMPLIFY_LEVEL })
    };
    let tolerance = match level {
        Some(l) => po::simplify_level_tolerance(l),
        None => given_tolerance.unwrap_or(1.0),
    };
    let opts = po::SimplifyOptions { tolerance: tolerance.clamp(1e-4, 1e4), corner_angle_deg: corner_angle, straight_lines, ..Default::default() };
    // A path with segments direct-selected simplifies only their runs, and keeps those runs (and the
    // other anchors it had selected) direct-selected.
    let roots = selected_roots(s)?;
    let (ids, before, after) = edit_paths(s, &roots, "Simplify", |path, anchors, segments, key| {
        let Some(picked) = selected_segments(path, anchors, segments).filter(|_| !whole) else {
            let Some(key) = key else { return (po::simplify_with(path, &opts), None, None) };
            let fit = po::simplify_with_origin(path, &opts);
            let key = po::refitted_key_anchor(path, &fit, key);
            return (fit.path, None, key);
        };
        let part = po::simplify_part(path, &picked, &opts);
        refitted_part(path, part, anchors, segments, key)
    })?;
    let mut out = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "before": before, "after": after });
    if let Some(l) = level {
        out["level"] = json!(l);
    }
    Ok(out)
}

/// A path with only the runs of `part` refitted, and what stays direct-selected: the anchors it had
/// selected that are still there, and the refitted runs (their anchors, and their segments when
/// segments were selected), and where the key anchor `key` went (`None` when it is gone).
fn refitted_part(
    original: &PathData,
    part: po::SimplifiedPart,
    anchors: Option<&BTreeSet<AnchorRef>>,
    segments: Option<&BTreeSet<SegmentRef>>,
    key: Option<AnchorRef>,
) -> (PathData, PartSelection, Option<AnchorRef>) {
    let mut kept: BTreeSet<AnchorRef> = anchors.into_iter().flatten().filter_map(|a| part.anchors.get(a).copied()).collect();
    for &(si, i) in &part.segments {
        let m = part.path.subpaths.get(si).map_or(1, |sp| sp.anchors.len().max(1));
        kept.extend([(si, i), (si, (i + 1) % m)]);
    }
    let segs = segments.map(|_| part.segments.clone());
    let key = key.and_then(|r| po::refitted_key_anchor_where(original, &part, r, |mapped| kept.contains(&mapped)));
    (part.path, Some((kept, segs)), key)
}

/// Auto-Smooth's adaptive level for the selection (`15..=65`), based on the irregularity of the
/// selected paths (or direct-selected segment runs).
pub fn auto_smooth_level(s: &Session) -> Result<f64> {
    let roots = selected_roots(s)?;
    auto_smooth_level_for(s, &roots, false)
}

fn auto_smooth_level_for(s: &Session, roots: &[NodeId], given: bool) -> Result<f64> {
    let st = s.doc()?;
    let (d, sel) = (&st.doc, &st.selection);
    let ids = path_ids(d, roots);
    if ids.is_empty() {
        return Err(EngineError::Other("Smooth: select paths".into()));
    }
    let targets: Vec<(&PathData, Option<BTreeSet<SegmentRef>>)> = ids
        .iter()
        .filter_map(|id| {
            let NodeKind::Path { path, .. } = &d.node(*id)?.kind else { return None };
            let picked = selected_segments(path, sel.anchors.get(id), sel.segments.get(id)).filter(|_| !given);
            Some((path, picked))
        })
        .collect();
    Ok(super::smooth::adaptive_auto_level(targets))
}

/// Object › Path › Smooth (`object.path.smooth`): progressive arc-length smoothing on each path
/// under the objects given or selected, as one undo step; level `0` leaves paths untouched, and
/// Auto-Smooth (`auto`) chooses an adaptive level (`15..=65`) from the targeted paths' irregularity.
/// A path with multiple adjacent anchor points or segments direct-selected (and no `ids` given)
/// smooths only the runs between them, keeping them selected; a path with only a single anchor or
/// no segment selected is smoothed whole.
fn smooth(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.path.smooth";
    let level = number_in(p, "level", super::smooth::SMOOTH_DEFAULT_LEVEL, (0.0, 100.0), C)?.round();
    let auto = switch_or(p, "auto", false, C)?;
    let given = p.get("ids").is_some_and(|v| !v.is_null());
    let roots = checked_ids_or_selection(s, p, C)?;
    let level = if auto { auto_smooth_level_for(s, &roots, given)? } else { level };
    let (ids, before, after) = edit_paths(s, &roots, "Smooth", |path, anchors, segments, key| {
        let Some(picked) = selected_segments(path, anchors, segments).filter(|_| !given) else {
            let Some(key) = key else { return (super::smooth::smooth_level(path, level), None, None) };
            let fit = super::smooth::smooth_level_with_origin(path, level);
            let key = po::refitted_key_anchor(path, &fit, key);
            return (fit.path, None, key);
        };
        refitted_part(path, super::smooth::smooth_part(path, &picked, level), anchors, segments, key)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "before": before, "after": after, "level": level }))
}

fn add_anchor_points(s: &mut Session, _: &Value) -> Result<Value> {
    let roots = selected_roots(s)?;
    let (ids, before, after) = edit_paths(s, &roots, "Add Anchor Points", |path, _, _, key| {
        // Each anchor k of a subpath with segments goes to 2k, with the new one of segment k after it.
        let key = key.and_then(|(si, k)| {
            let sp = path.subpaths.get(si).filter(|sp| k < sp.anchors.len())?;
            Some((si, if sp.segment_count() == 0 { k } else { 2 * k }))
        });
        (po::add_anchor_points(path), None, key)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "before": before, "after": after }))
}

// ---------- Split Into Grid ----------

/// One direction of the grid: the (gutter, total size) of `n` rows or columns. A `size` for each
/// makes the total; otherwise it is `total`, or `extent` (the selection's) when neither is given.
fn grid_axis(p: &Value, n: f64, [size, gutter, total]: [&str; 3], extent: f64) -> Option<(f64, f64)> {
    let gutter = len_param(p, gutter).or_else(|| len_param(p, "gutter")).unwrap_or(12.0).max(0.0);
    let gutters = (n - 1.0) * gutter;
    // Check the requested space before adding the document origin: rounding a fractional
    // origin into a rectangle can otherwise make zero-sized cells look positive.
    let (total, has_room) = match len_param(p, size) {
        Some(size) => (n * size + gutters, size > 0.0),
        None => {
            let total = len_param(p, total).unwrap_or(extent);
            // The total, the gutter and their product are rounded too (3 * 0.3 is below 0.9), each
            // by at most about half of `EPSILON * total`, so room within that error is none.
            (total, total - gutters > 2.0 * f64::EPSILON * total)
        }
    };
    (total.is_finite() && has_room).then_some((gutter, total))
}

fn split_into_grid(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.path.splitIntoGrid";
    let rows = number_given(p, "rows", C)?.unwrap_or(2.0).round();
    let cols = number_given(p, "columns", C)?.unwrap_or(2.0).round();
    if !(1.0..=500.0).contains(&rows) || !(1.0..=500.0).contains(&cols) {
        return Err(bad(C, "rows and columns must be 1..500"));
    }
    let add_guides = switch_or(p, "addGuides", false, C)?;
    // Each distance [`grid_axis`] reads is a number, a string with a unit or null, checked before the
    // selection, so a bad one is an error whatever is selected.
    for key in ["height", "rowGutter", "totalHeight", "width", "columnGutter", "totalWidth", "gutter"] {
        length_given(p, key, C)?;
    }
    let too_small = || EngineError::Other("Split Into Grid: select paths large enough for the grid".into());
    // The selected paths, back to front: one grid over them all replaces them, where the topmost
    // one was and painted as it is.
    let d = &s.doc()?.doc;
    let roots = selected_roots(s)?;
    let paths: Vec<&Node> =
        roots.iter().filter_map(|id| d.node(*id)).filter(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).collect();
    let Some((top, below)) = paths.split_last().map(|(top, below)| (Node::clone(top), below.iter().map(|n| n.id).collect::<Vec<_>>())) else {
        return Err(too_small());
    };
    let Some(b) = paths.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)) else { return Err(too_small()) };
    let (row_gutter, height) = grid_axis(p, rows, ["height", "rowGutter", "totalHeight"], b.height()).ok_or_else(too_small)?;
    let (col_gutter, width) = grid_axis(p, cols, ["width", "columnGutter", "totalWidth"], b.width()).ok_or_else(too_small)?;
    let (rows, cols) = (rows as usize, cols as usize);
    let cells = po::split_into_grid(craft_geom::Rect::new(b.x0, b.y0, b.x0 + width, b.y0 + height), rows, cols, (row_gutter, col_gutter));
    // A cell smaller than the rounding of the coordinates it lies at has edges that meet, so each
    // column is checked in the first row and each row in its first cell, where the cells lie.
    let has_size = |c: &PathData| c.bounds().is_some_and(|b| b.x1 > b.x0 && b.y1 > b.y0);
    if cells.is_empty() || !cells.iter().take(cols).chain(cells.iter().step_by(cols)).all(has_size) {
        return Err(too_small());
    }
    let mut edges: Vec<(bool, f64)> = Vec::new();
    if add_guides {
        // Row-major cells: the first row has the column edges, each row's first cell the row edges.
        let bounds = cells.iter().filter_map(PathData::bounds);
        edges.extend(bounds.clone().take(cols).flat_map(|c| [(true, c.x0), (true, c.x1)]));
        edges.extend(bounds.step_by(cols).flat_map(|c| [(false, c.y0), (false, c.y1)]));
        // Without a gutter, neighbours share an edge.
        edges.dedup_by(|a, b| a.0 == b.0 && (a.1 - b.1).abs() < 1e-9);
    }
    let ids = s.edit("Split Into Grid", |d, sel| {
        let sources: Vec<_> = below.iter().copied().chain([top.id]).collect();
        let mut role = top.clone();
        super::object::mark_replacement(d, &sources, &mut role);
        d.remove_many(&below)?;
        let (par, idx, _) = d.position(top.id).ok_or(EngineError::NoNode(top.id))?;
        let layer = d.layer_containing(top.id);
        d.remove(top.id)?;
        let mut nodes: Vec<_> = cells.into_iter().map(|c| shape_node(d, c, Some(&top))).collect();
        if role.is_clipping_path() {
            // All cells together replace the mask; no individual cell may take over its role.
            let mut group = Node::group(d.alloc_id(), nodes.into_iter().map(Arc::new).collect());
            group.set_clipping_path(true);
            d.clipping_replacements.push((role.id, group.id));
            group.extras_mut().clip_pieces = true;
            nodes = vec![group];
        }
        let mut out = Vec::with_capacity(nodes.len());
        for (k, node) in nodes.into_iter().enumerate() {
            out.push(d.insert(par, idx + k, node)?);
        }
        for &(vertical, pos) in &edges {
            d.add_ruler_guide(&vectorcraft_doc::Guide { layer, ..vectorcraft_doc::Guide::new(vertical, pos) });
        }
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "guides": edges.len() }))
}

// ---------- Clean Up ----------

fn is_painted(a: &Appearance) -> bool {
    a.items.iter().any(|i| match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
    })
}

/// Hairline Slivers' width by default, in points: 0.03 mm, VectorCraft's own value.
pub const HAIRLINE_SLIVER_WIDTH: f64 = 0.03 * 72.0 / 25.4;
/// The widths Hairline Slivers takes, in points.
pub const HAIRLINE_SLIVER_WIDTH_RANGE: std::ops::RangeInclusive<f64> = 0.001..=3.0;

/// The Hairline Slivers width `p` gives as `key` (by default [`HAIRLINE_SLIVER_WIDTH`]; a string
/// with a unit reads too): an error when it is not a distance in [`HAIRLINE_SLIVER_WIDTH_RANGE`].
pub(crate) fn sliver_width(p: &Value, key: &str, cmd: &str) -> Result<f64> {
    let w = length_given(p, key, cmd)?.unwrap_or(HAIRLINE_SLIVER_WIDTH);
    if !HAIRLINE_SLIVER_WIDTH_RANGE.contains(&w) {
        let (lo, hi) = (HAIRLINE_SLIVER_WIDTH_RANGE.start(), HAIRLINE_SLIVER_WIDTH_RANGE.end());
        return Err(bad(cmd, format!("`{key}` must be from {lo} to {hi} pt")));
    }
    Ok(w)
}

/// Hairline Slivers: is `n` a path or compound path (not a guide or clipping path) whose subpaths
/// are all closed, with a visible fill, no visible stroke and no effect (on the object or on a fill or stroke),
/// whose fill no circle `width` across fits inside? A compound path is measured as one fill.
/// `None` when the fill can't be measured with what is left of `budget` ([`po::thinner_than_within`]).
/// A hidden member of a compound path is measured too, since the compound path paints it.
fn is_hairline_sliver(n: &Node, width: f64, budget: &mut po::ThicknessBudget) -> Option<bool> {
    // A shape with no fill that paints is left to Unpainted Objects.
    if !n.appearance.has_drawn_fill() || draws_beyond_its_fill(&n.appearance) {
        return Some(false);
    }
    let (subpaths, rule): (Vec<&SubPath>, FillRule) = match &n.kind {
        NodeKind::Path { path, rule, guide: false, clipping: false, .. } => (path.subpaths.iter().collect(), *rule),
        NodeKind::Compound { children, rule } => {
            let mut all = vec![];
            for c in children {
                let NodeKind::Path { path, guide: false, .. } = &c.kind else { return Some(false) };
                all.extend(path.subpaths.iter());
            }
            (all, *rule)
        }
        _ => return Some(false),
    };
    // Paths of one anchor are stray points, and open paths are lines.
    if subpaths.is_empty() || subpaths.iter().any(|sp| !sp.closed || sp.anchors.len() < 2) {
        return Some(false);
    }
    po::thinner_than_within(&PathData::new(subpaths.into_iter().cloned().collect()), rule, width, budget)
}

/// Does `a` paint anything beyond the fill of the geometry it is on: a stroke that draws, or an
/// effect on the object or on one of its fills and strokes?
fn draws_beyond_its_fill(a: &Appearance) -> bool {
    a.has_drawn_stroke() || !a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty())
}

/// A group that stands for live or generated art (Live Paint, a graph, a dimension, a flare, a
/// tracing result, objects on a path, a compound shape, type's glyph outlines, the pieces a clipping
/// path paints and the like), as Artwork Cleanup's checks find most of them: Hairline Slivers
/// leaves its members alone.
fn holds_generated_art(n: &Node) -> bool {
    n.extras().type_outlines || holds_live_art(n)
}

/// [`holds_generated_art`] without type's glyph outlines, which nothing makes again.
fn holds_live_art(n: &Node) -> bool {
    let e = n.extras();
    vectorcraft_tools::builder::is_live_paint(n)
        || e.clip_pieces
        || e.graph.is_some()
        || e.shaper.is_some()
        || e.dimension.is_some()
        || e.flare.is_some()
        || e.trace.is_some()
        || e.objects_on_path.is_some()
        || e.live_paint_gaps.is_some()
        || e.compound_shape
}

/// The objects Hairline Slivers finds in `d` for `width`.
pub(crate) struct Slivers {
    pub ids: Vec<NodeId>,
    /// Closed paths and compound paths whose fill couldn't be measured, which are left as they are.
    pub unmeasured: Vec<NodeId>,
}

/// The status-bar warning for `count` shapes Hairline Slivers couldn't measure, when there are any.
pub(crate) fn unmeasured_warning(count: usize) -> Option<String> {
    (count > 0).then(|| {
        format!(
            "Hairline Slivers: {count} shapes could not be measured (too complex, or past the limit of work for one run) and were left as they are"
        )
    })
}

/// The hairline slivers ([`is_hairline_sliver`]) among the visible, unlocked objects of `d` (not
/// those on a locked artboard or in a template layer) for which `within` holds, in the layers and
/// groups of the whole document. A compound path counts as one object. The clipping paths of groups
/// and layers (and all of a clipping group used as one), the members of live and generated art,
/// objects at 0 % opacity and everything in a group or layer at 0 %, and the members of groups and
/// layers whose own stroke or effect paints them are left out.
pub(crate) fn hairline_slivers(d: &Document, width: f64, within: &dyn Fn(NodeId) -> bool) -> Slivers {
    struct Walk<'a> {
        width: f64,
        locks: LockedArtboards<'a>,
        within: &'a dyn Fn(NodeId) -> bool,
        // One budget for the whole document, so that thousands of shapes that need a search take
        // a bounded time; the shapes after it runs out count as unmeasured.
        budget: po::ThicknessBudget,
        out: Vec<(NodeId, Option<bool>)>,
    }
    fn visit(n: &Node, clip_path: bool, w: &mut Walk<'_>) {
        // An object at 0 % opacity, or anything in a group or layer at 0 %, paints nothing.
        if !n.visible || n.locked || n.is_template() || clip_path || n.opacity <= 0.0 {
            return;
        }
        match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                if holds_generated_art(n) || draws_beyond_its_fill(&n.appearance) {
                    return;
                }
                let clip = n.clipping_path_index();
                for (i, c) in children.iter().enumerate() {
                    visit(c, Some(i) == clip, w);
                }
            }
            // Art on a locked artboard, or outside `within`, is left out before it is measured.
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !w.locks.holds_id(n.id) && (w.within)(n.id) => {
                match is_hairline_sliver(n, w.width, &mut w.budget) {
                    Some(false) => {}
                    found => w.out.push((n.id, found)),
                }
            }
            _ => {}
        }
    }
    let mut w = Walk { width, locks: d.locked_artboards(), within, budget: po::ThicknessBudget::document(), out: vec![] };
    for l in &d.layers {
        visit(l, false, &mut w);
    }
    let mut found = w.out;
    let editable = d.editable();
    found.retain(|(id, _)| editable(*id));
    let (sure, unsure): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, f)| f.is_some());
    Slivers { ids: sure.into_iter().map(|(id, _)| id).collect(), unmeasured: unsure.into_iter().map(|(id, _)| id).collect() }
}

fn clean_up(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.path.cleanUp";
    let stray = switch_or(p, "strayPoints", true, C)?;
    let unpainted = switch_or(p, "unpaintedObjects", true, C)?;
    let empty_text = switch_or(p, "emptyTextPaths", true, C)?;
    let slivers = switch_or(p, "hairlineSlivers", false, C)?;
    let width = sliver_width(p, "sliverWidth", C)?;
    let (found, warning) = {
        let d = &s.doc()?.doc;
        let mut v = vec![];
        fn visit(n: &Node, parent_compound: bool, parent_clip: bool, clip_path: bool, v: &mut Vec<NodeId>, opts: (bool, bool, bool)) {
            let (stray, unpainted, empty_text) = opts;
            // The clipping path of a group or layer stays as it is, whatever kind of object it is,
            // and so does everything a group or compound path used as one holds.
            if parent_clip && clip_path {
                return;
            }
            match &n.kind {
                NodeKind::Path { path, clipping, guide, .. } => {
                    if *guide || *clipping {
                        return;
                    }
                    if (stray && path.anchor_count() <= 1) || (unpainted && !parent_compound && !is_painted(&n.appearance)) {
                        v.push(n.id);
                    }
                }
                NodeKind::Compound { children, .. } => {
                    if unpainted && !is_painted(&n.appearance) {
                        v.push(n.id);
                        return;
                    }
                    for c in children {
                        visit(c, true, false, false, v, opts);
                    }
                }
                NodeKind::Text(t) if empty_text && t.plain_text().trim().is_empty() => v.push(n.id),
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                    let clip = n.clipping_path_index();
                    for (i, c) in children.iter().enumerate() {
                        visit(c, false, clip.is_some(), Some(i) == clip, v, opts);
                    }
                }
                _ => {}
            }
        }
        for l in &d.layers {
            visit(l, false, false, false, &mut v, (stray, unpainted, empty_text));
        }
        let editable = d.editable();
        v.retain(|id| editable(*id));
        let mut warning = None;
        if slivers {
            let found = hairline_slivers(d, width, &|_| true);
            let listed: BTreeSet<NodeId> = v.iter().copied().collect();
            // A shape another option removes isn't left as it is.
            warning = unmeasured_warning(found.unmeasured.iter().filter(|id| !listed.contains(id)).count());
            v.extend(found.ids.into_iter().filter(|id| !listed.contains(id)));
        }
        (v, warning)
    };
    let reply = |removed: usize| match &warning {
        Some(w) => json!({ "removed": removed, "warning": w }),
        None => json!({ "removed": removed }),
    };
    if found.is_empty() {
        return Ok(reply(0));
    }
    s.edit("Clean Up", |d, _| {
        let mut gone = Beside::replacing(d, &found);
        for id in &found {
            if d.node(*id).is_some() {
                gone.put(d, *id, vec![])?;
            }
        }
        gone.finish(d)
    })?;
    Ok(reply(found.len()))
}

// ---------- Divide Objects Below ----------

/// Whether `sp` is an open path that Divide Objects Below cuts along as a line. One whose last anchor
/// sits on its first, as near as path operations tell points apart, cuts out the area inside it as a
/// closed path does.
fn is_open_line(sp: &SubPath) -> bool {
    !sp.closed && sp.anchors.first().zip(sp.anchors.last()).is_some_and(|(a, b)| a.p.distance(b.p) >= po::DEFAULT_PRECISION)
}

/// A cutter with open lines ([`is_open_line`]).
struct Lines {
    /// The path and its fill rule.
    path: PathData,
    rule: FillRule,
    /// Its open lines, and the outline of what its closed subpaths fill.
    cuts: PathData,
    /// The straight line between the ends of each open line, which closes it.
    closings: Vec<Line>,
}

impl Lines {
    /// The two sides of `part` when the cutter, closed, divides it and no line that closes it enters
    /// `part`: then the drawn lines alone make the cut. [`cut_along`] tries this when the planar map
    /// gives no pieces that add up to `part`, or refuses the paths as too complex.
    fn closed_cut(&self, part: &PathData, outline: &BezPath) -> Option<[PathData; 2]> {
        if self.closings.iter().any(|line| enters(*line, outline)) {
            return None;
        }
        let side = |op| po::try_boolean(part, FillRule::NonZero, &self.path, self.rule, op, po::DEFAULT_PRECISION).ok().filter(|p| !p.is_empty());
        let inside = side(BoolOp::Intersect)?;
        Some([side(BoolOp::Difference)?, inside])
    }
}

/// Whether `line` meets the closed `outline` or starts inside it.
fn enters(line: Line, outline: &BezPath) -> bool {
    outline.winding(line.p0) != 0 || outline.segments().any(|s| !s.intersect_line(line).is_empty())
}

/// The pieces of the area `rule` fills in `path`, cut along every line of `cutter`: one for each
/// piece of a part that the cutter cuts in two or more, after one with the parts it doesn't. `None`
/// when it cuts none.
fn cut_along(path: &PathData, rule: FillRule, cutter: &Lines) -> std::result::Result<Option<Vec<PathData>>, String> {
    // Lines inside the fill, where the path crosses itself, don't cut it.
    let whole = po::try_normalize(path, rule).map_err(|e| e.to_string())?;
    let shapes = [po::Shape::new(cutter.cuts.clone(), FillRule::NonZero, 1), po::Shape::new(whole.clone(), FillRule::NonZero, 0)];
    let faces = po::try_pathfinder_with(PathfinderOp::Divide, &shapes, po::DEFAULT_PRECISION);
    let refused = faces.as_ref().err().map(|e| format!("{e} to cut with the open path"));
    let parts: Vec<(Rect, BezPath, PathData)> =
        super::draw2::components(&whole).into_iter().filter_map(|part| Some((part.bounds()?, part.to_bezpath(), part))).collect();
    let mut faces_of = vec![vec![]; parts.len()];
    for face in faces.unwrap_or_default().into_iter().filter(|face| face.key == 0) {
        let Some(at) = po::interior_point(&face.path) else { continue };
        if let Some(part) = parts.iter().position(|(bounds, outline, _)| bounds.contains(at) && outline.winding(at) != 0) {
            // A line that runs into a loop of the cutter would stay in the outline around the loop.
            faces_of[part].push(po::try_normalize(&face.path, FillRule::NonZero).map_err(|e| e.to_string())?);
        }
    }
    let reach = cutter.path.bounds().unwrap_or_default();
    let (mut uncut, mut pieces) = (vec![], vec![]);
    for ((bounds, outline, part), faces) in parts.into_iter().zip(faces_of) {
        let area: f64 = faces.iter().map(|face| face.to_bezpath().area().abs()).sum();
        let adds_up = (area - outline.area().abs()).abs() <= po::DEFAULT_PRECISION * (part.length() + cutter.cuts.length());
        if faces.len() > 1 && adds_up {
            pieces.extend(faces);
        } else if !bounds.overlaps(reach) {
            uncut.extend(part.subpaths);
        } else if let Some(sides) = cutter.closed_cut(&part, &outline) {
            pieces.extend(sides.iter().flat_map(super::draw2::components));
        } else if let Some(e) = &refused {
            return Err(e.clone());
        } else if faces.len() > 1 {
            return Err("the pieces don't add up to the object".into());
        } else {
            uncut.extend(part.subpaths);
        }
    }
    if pieces.is_empty() {
        return Ok(None);
    }
    if !uncut.is_empty() {
        pieces.insert(0, PathData::new(uncut));
    }
    Ok(Some(pieces))
}

fn divide_objects_below(s: &mut Session, _: &Value) -> Result<Value> {
    let roots = selected_roots(s)?;
    let [cutter_id] = roots[..] else { return Err(EngineError::Other("Divide Objects Below: select exactly one path".into())) };
    let failure = |e: &str| format!("Divide Objects Below: {e}");
    let (ids, failed) = s.edit("Divide Objects Below", |d, sel| {
        let cutter = d.node(cutter_id).cloned().ok_or(EngineError::NoNode(cutter_id))?;
        let Some((cpath, crule)) = node_path(&cutter).filter(|_| !matches!(cutter.kind, NodeKind::Text(_))) else {
            return Err(EngineError::Other("Divide Objects Below: select a path".into()));
        };
        let Some(cb) = cpath.bounds() else { return Err(EngineError::Other("empty cutter".into())) };
        // An open path cuts as it is drawn. Its closed subpaths, if any, cut along the outline of what they fill.
        let (open, closed): (Vec<SubPath>, Vec<SubPath>) = cpath.subpaths.iter().cloned().partition(is_open_line);
        let lines = if open.is_empty() {
            None
        } else {
            let mut cuts = po::try_normalize(&PathData::new(closed), crule).map_err(|e| EngineError::Other(failure(&e.to_string())))?;
            let closings = open.iter().filter_map(|sp| Some(Line::new(sp.anchors.first()?.p, sp.anchors.last()?.p))).collect();
            cuts.subpaths.extend(open);
            Some(Lines { path: cpath.clone(), rule: crule, cuts, closings })
        };
        let cutter_pos = d.index_path(cutter_id).unwrap_or_default();
        let mut targets = vec![];
        for l in &d.layers {
            l.walk(&mut |n| {
                if let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind
                    && path.is_closed()
                {
                    targets.push(n.id);
                }
                if matches!(n.kind, NodeKind::Compound { .. }) {
                    targets.push(n.id);
                }
            });
        }
        // Compound children are handled via their compound.
        targets.retain(|id| !matches!(d.parent_of(*id).and_then(|p| d.node(p)).map(|p| &p.kind), Some(NodeKind::Compound { .. })));
        let editable = d.editable();
        targets.retain(|id| {
            *id != cutter_id
                && editable(*id)
                && d.is_visible(*id)
                && d.index_path(*id).is_some_and(|ip| ip < cutter_pos)
                && d.node(*id).and_then(Node::geometric_bounds).is_some_and(|b| b.overlaps(cb))
        });
        drop(editable);
        let mut out = vec![];
        let mut failed = None;
        let mut cut = Beside::replacing(d, &[targets.as_slice(), &[cutter_id]].concat());
        for t in targets {
            let Some(n) = d.node(t).cloned() else { continue };
            let Some((tp, tr)) = node_path(&n) else { continue };
            let pieces = if let Some(lines) = &lines {
                match cut_along(&tp, tr, lines) {
                    Ok(Some(pieces)) => pieces,
                    Ok(None) => continue,
                    Err(e) => {
                        failed.get_or_insert(e);
                        continue;
                    }
                }
            } else {
                let part = |op: BoolOp| po::try_boolean(&tp, tr, &cpath, crule, op, po::DEFAULT_PRECISION);
                match part(BoolOp::Intersect).and_then(|inside| Ok((inside, part(BoolOp::Difference)?))) {
                    Ok((inside, outside)) if inside.is_empty() || outside.is_empty() => continue,
                    Ok((inside, outside)) => vec![outside, inside],
                    Err(e) => {
                        failed.get_or_insert(e.to_string());
                        continue;
                    }
                }
            };
            let mut role = n.clone();
            super::object::mark_replacement(d, &[t], &mut role);
            // The pieces keep the gradients where the whole object has them. Those of a key of a blend stay one path,
            // which the gradients still fit.
            let mut look = n;
            if !is_blend_key(d, t) {
                look.appearance = placed_style_of(d, &look).appearance.into();
            }
            let pieces: Vec<Node> = pieces.into_iter().map(|piece| shape_node(d, piece, Some(&look))).collect();
            let pieces = if role.is_clipping_path() {
                // All pieces together replace the clipping path, which keeps its whole region.
                let mut group = Node::group(d.alloc_id(), pieces.into_iter().map(Arc::new).collect());
                group.set_clipping_path(true);
                group.extras_mut().clip_pieces = true;
                d.clipping_replacements.push((t, group.id));
                vec![group]
            } else {
                as_one_key(d, t, pieces)
            };
            out.extend(pieces.iter().map(|p| p.id));
            cut.put(d, t, pieces)?;
        }
        if out.is_empty() {
            return Err(EngineError::Other(failure(failed.as_deref().unwrap_or("the path cuts no object below it"))));
        }
        cut.put(d, cutter_id, vec![])?;
        cut.finish(d)?;
        sel.set(out.iter().copied());
        Ok((out, failed))
    })?;
    let mut reply = ids_json(&ids);
    if let Some(e) = failed {
        reply["warning"] = json!(failure(&format!("an object was not cut: {e}")));
    }
    Ok(reply)
}

#[cfg(test)]
mod unite_tests {
    use super::*;
    use craft_geom::Point;

    /// A session with two sets of 1,100 crossing bars, too many to combine: a clip group that they clip,
    /// a compound shape of them and a black square. The clip group holds a yellow square and a blue one
    /// beside it.
    fn session_with_bars_too_complex_to_combine() -> (Session, [NodeId; 3]) {
        use vectorcraft_color::Color;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let bars = |across: bool| {
            let bar = |i: u32| {
                let at = f64::from(i) * 0.5;
                let rect = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
                craft_geom::shapes::rectangle(rect).subpaths
            };
            PathData::new((0..1100).flat_map(bar).collect())
        };
        let mut path =
            |path: PathData, color: Color| Arc::new(Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0)));
        let square = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0));
        let yellow = path(square(0.0), Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 });
        let blue = path(square(20.0), Color::Cmyk { c: 1.0, m: 0.6, y: 0.0, k: 0.0 });
        let black = Arc::unwrap_or_clone(path(square(40.0), Color::BLACK));
        let shape_members = vec![path(bars(true), Color::BLACK), path(bars(false), Color::BLACK)];
        let clip_members = vec![path(bars(true), Color::BLACK), path(bars(false), Color::BLACK)];
        let mut shape = Node::group(doc.alloc_id(), shape_members);
        shape.extras_mut().compound_shape = true;
        let mut clip = Node::group(doc.alloc_id(), clip_members);
        clip.extras_mut().clip_intersect = true;
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), yellow, blue], clip: true });
        let layer = doc.layers[0].id;
        let ids = [group, shape, black].map(|n| doc.insert(Some(layer), 0, n).unwrap());
        (s, ids)
    }

    #[test]
    fn pathfinder_leaves_art_too_complex_to_combine_unchanged() {
        let (mut s, [group, shape, black]) = session_with_bars_too_complex_to_combine();
        for id in [group, shape] {
            for (command, label, ids) in [("object.pathfinder.unite", "Unite", vec![id]), ("object.pathfinder.trap", "Trap", vec![id, black])] {
                s.execute("select.set", &json!({"ids": ids})).unwrap();
                let before = s.doc().unwrap().doc.clone();
                let error = s.execute(command, &json!({})).unwrap_err();
                assert_eq!(error.to_string(), format!("{label}: {}", po::PathOpsError::TooComplex), "{ids:?}");
                assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "{command} {ids:?}");
            }
        }
    }

    /// Traps between the objects of one clip group go inside it, where its clipping path clips them,
    /// so they are made also when that path clips by only some of its members or is a compound shape
    /// too complex to combine. Traps with an object outside the group need the region of that path.
    #[test]
    fn trap_works_inside_a_clip_group_whose_clipping_path_is_too_complex_to_combine() {
        for compound in [false, true] {
            let (mut s, [group, _, black]) = session_with_bars_too_complex_to_combine();
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let clip = Arc::make_mut(&mut doc.node_mut(group).unwrap().children_mut().unwrap()[0]);
            (clip.extras_mut().compound_shape, clip.extras_mut().clip_intersect) = (compound, !compound);
            s.execute("select.set", &json!({"ids": [group, black]})).unwrap();
            let error = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap_err();
            assert_eq!(error.to_string(), format!("Trap: {}", po::PathOpsError::TooComplex), "compound shape: {compound}");
            s.execute("select.set", &json!({"ids": [group]})).unwrap();
            let made = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap();
            let traps = NodeId(made["ids"][0].as_u64().unwrap());
            assert_eq!(s.doc().unwrap().doc.parent_of(traps), Some(group), "compound shape: {compound}");
        }
    }

    /// A Transform effect on the clip group makes Trap take its shapes as the canvas shows them, cut to the
    /// region of the clipping path. Without that region the command stops.
    #[test]
    fn trap_refuses_a_transformed_clip_group_whose_clipping_path_is_too_complex_to_combine() {
        for compound in [false, true] {
            let (mut s, [group, _, black]) = session_with_bars_too_complex_to_combine();
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let n = doc.node_mut(group).unwrap();
            let params = json!({"moveH": 5.0});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            let clip = Arc::make_mut(&mut n.children_mut().unwrap()[0]);
            (clip.extras_mut().compound_shape, clip.extras_mut().clip_intersect) = (compound, !compound);
            s.execute("select.set", &json!({"ids": [group, black]})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let error = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap_err();
            assert_eq!(error.to_string(), format!("Trap: {}", po::PathOpsError::TooComplex), "compound shape: {compound}");
            assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "compound shape: {compound}");
        }
    }

    /// 200 squares in one place overlap in 19,900 pairs, past the budget that the area of a compound
    /// shape is kept in while it is live. Unite takes them as its members.
    #[test]
    fn unite_combines_a_compound_shape_past_the_live_budget() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let members = (0..200).map(|_| Arc::new(Node::path(doc.alloc_id(), square.clone(), Appearance::default_art()))).collect();
        let mut shape = Node::group(doc.alloc_id(), members);
        shape.extras_mut().compound_shape = true;
        assert!(vectorcraft_render::effects::compound_shape_area(None, &shape, None).is_none(), "past the budget");
        let layer = doc.layers[0].id;
        let shape = doc.insert(Some(layer), 0, shape).unwrap();
        s.execute("select.set", &json!({"ids": [shape]})).unwrap();
        let made = s.execute("object.pathfinder.unite", &json!({})).unwrap();
        let united = NodeId(made["ids"][0].as_u64().unwrap());
        let (path, rule) = node_path(s.doc().unwrap().doc.node(united).unwrap()).unwrap();
        assert!((po::area(&path, rule).abs() - 400.0).abs() < 0.1);
    }

    #[test]
    fn clipping_ignores_only_unused_open_handles() {
        let rule = FillRule::NonZero;
        let clip = Clip { path: craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), rule, nested: false };
        let open = SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), false);
        let invalid = Point::new(f64::INFINITY, 0.0);
        let mut unused = open.clone();
        unused.anchors[0].h_in = invalid;
        unused.anchors[2].h_out = invalid;
        let (shown, _) = clipped(PathData::single(unused.clone()), rule, &clip, false, UNITE_RUN_PRECISION).unwrap();
        assert!(shown.is_empty());

        let mut used = open;
        used.anchors[0].h_out = invalid;
        unused.closed = true;
        for sub in [used, unused] {
            let e = clipped(PathData::single(sub), rule, &clip, false, UNITE_RUN_PRECISION).map(|_| ()).unwrap_err();
            assert_eq!(e.to_string(), "paths contain invalid coordinates");
        }
    }

    /// Unite takes a closed shape strictly inside an upright rectangular clip as it is, with its own fill rule,
    /// and cuts every other one.
    #[test]
    fn unite_cuts_only_the_shapes_that_a_clip_can_change() {
        use craft_geom::shapes::{ellipse, rectangle};

        let clip = |path: PathData| Clip { path, rule: FillRule::NonZero, nested: false };
        let upright = || clip(rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let diamond = [(50.0, -50.0), (150.0, 50.0), (50.0, 150.0), (-50.0, 50.0)].map(Point::from);
        let turned = clip(PathData::single(SubPath::polyline(&diamond, true)));
        let crossed = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0), (100.0, 100.0)].map(Point::from);
        let crossed = clip(PathData::single(SubPath::polyline(&crossed, true)));
        let round = clip(ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let (square, disk) = (rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), ellipse(Rect::new(40.0, 20.0, 60.0, 40.0)));
        let ring = PathData::new([square.subpaths.clone(), rectangle(Rect::new(45.0, 45.0, 55.0, 55.0)).subpaths].concat());
        let twice = PathData::new([square.subpaths.clone(), square.subpaths.clone()].concat());
        let mut open = square.clone();
        open.subpaths[0].closed = false;
        let sliver = rectangle(Rect::new(40.0, 40.0, 60.0, 40.000_000_1));
        let cases = [
            ("inside", square.clone(), FillRule::NonZero, upright(), false),
            ("curves inside", disk, FillRule::NonZero, upright(), false),
            ("ring inside", ring, FillRule::EvenOdd, upright(), false),
            ("on the edge", rectangle(Rect::new(0.0, 40.0, 60.0, 60.0)), FillRule::NonZero, upright(), true),
            ("partly outside", rectangle(Rect::new(-10.0, 40.0, 60.0, 60.0)), FillRule::NonZero, upright(), true),
            ("open", open, FillRule::NonZero, upright(), true),
            ("nothing filled", twice, FillRule::EvenOdd, upright(), true),
            ("sliver", sliver, FillRule::NonZero, upright(), true),
            ("turned clip", square.clone(), FillRule::NonZero, turned, true),
            ("crossed clip", square.clone(), FillRule::NonZero, crossed, true),
            ("round clip", square, FillRule::NonZero, round, true),
        ];
        for (name, path, rule, clip, cut) in cases {
            let before = UNITE_CUTS.get();
            let (shown, shown_rule) = unite_operand(path.clone(), rule, &clip, UNITE_RUN_PRECISION).unwrap();
            assert_eq!(UNITE_CUTS.get() - before, usize::from(cut), "{name}");
            if cut {
                let expected = clipped(path, rule, &clip, false, UNITE_RUN_PRECISION).unwrap();
                assert!((shown, shown_rule) == expected, "{name}");
            } else {
                assert!((shown, shown_rule) == (path, rule), "{name}");
            }
        }
    }

    /// The members of nested clip groups that the masks do not cut give the shape that Unite makes of them without
    /// the masks, and shapes that touch along an edge become one contour. Only the member partly outside is cut.
    #[test]
    fn unite_of_nested_clip_groups_cuts_only_the_member_partly_outside() {
        let unite = |clips: bool, outside: bool| {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let mut make = |command: &str, p: Value| s.execute(command, &p).unwrap()["id"].as_u64().unwrap();
            let mut rect = |x: f64, y: f64, size: f64| make("shape.rectangle", json!({"x": x, "y": y, "width": size, "height": size}));
            // Two that touch, and one apart from all others.
            let mut ids = vec![rect(20.0, 20.0, 20.0), rect(40.0, 20.0, 20.0), rect(120.0, 120.0, 20.0)];
            if outside {
                ids.push(rect(180.0, 20.0, 80.0));
            }
            if clips {
                ids.push(rect(0.0, 0.0, 250.0));
                let outer = rect(-50.0, -50.0, 250.0);
                let inner = make("object.clippingMask.make", json!({"ids": ids}));
                ids = vec![make("object.clippingMask.make", json!({"ids": [inner, outer]}))];
            }
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let before = UNITE_CUTS.get();
            let made = s.execute("object.pathfinder.unite", &json!({})).unwrap();
            let united = NodeId(made["ids"][0].as_u64().unwrap());
            let (path, _) = node_path(s.doc().unwrap().doc.node(united).unwrap()).unwrap();
            (path, UNITE_CUTS.get() - before)
        };
        let (plain, _) = unite(false, false);
        assert_eq!(plain.subpaths.len(), 2);
        assert!(unite(true, false) == (plain, 0));
        let (path, cuts) = unite(true, true);
        assert_eq!((path.subpaths.len(), cuts), (3, 1));
        assert!((po::area(&path, FillRule::NonZero).abs() - (1200.0 + 20.0 * 80.0)).abs() < 0.1);
    }

    #[test]
    fn unite_bounds_follow_the_straight_closing_chord_in_both_axes() {
        let mut open = SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), false);
        open.anchors[0].h_out = Point::new(0.0, -20.0);
        open.anchors[0].h_in = Point::new(-100.0, 0.0);
        open.anchors[2].h_out = Point::new(100.0, 0.0);
        let straight = open.closed_for_fill();
        let mut curved = open.clone();
        curved.closed = true;
        for axes in [Affine::IDENTITY, Affine::rotate(0.5)] {
            let bounds = unite_control_bounds(&open, axes).unwrap();
            assert_eq!(bounds, unite_control_bounds(&straight, axes).unwrap());
            assert_eq!(bounds.union_pt(axes * open.anchors[0].h_out), bounds);
            assert!(unite_control_bounds(&curved, axes).unwrap().width() > bounds.width());
        }
    }

    /// An open path that crosses itself too often to be measured is not taken for a line, which fills nothing.
    #[test]
    fn an_open_path_too_complex_to_measure_does_not_count_as_one_without_area() {
        // 2,200 lines across and 2,200 down in one path: 4,840,000 pairs of them can cross.
        let (step, side) = (|i: u32| f64::from(i) * 0.25, |i: u32| 550.0 * f64::from(i % 2));
        let across = (0..=2200).map(|i| Point::new(side(i), step(i)));
        let down = (0..=2200).map(|i| Point::new(step(i), side(i)));
        let open = |points: Vec<Point>| PathData::single(SubPath::polyline(&points, false));
        let rule = FillRule::EvenOdd;
        let tangle = open(across.clone().chain(down.clone()).collect());
        assert_eq!(po::try_area(&tangle, rule), Err(po::PathOpsError::TooComplex));
        assert!(!fills_nothing(&tangle, rule) && !has_open_subpath_without_area(&tangle, rule));

        let mut split_tangle =
            PathData::new(vec![SubPath::polyline(&across.collect::<Vec<_>>(), false), SubPath::polyline(&down.collect::<Vec<_>>(), false)]);
        assert_eq!(po::try_area(&split_tangle, rule), Err(po::PathOpsError::TooComplex));
        close_filled(&mut split_tangle, rule);
        assert_eq!([split_tangle.subpaths[0].closed, split_tangle.subpaths[1].closed], [true, true]);

        let line = open([0.0, 5.0, 10.0].map(|x| Point::new(x, 0.0)).to_vec());
        assert!(fills_nothing(&line, rule) && has_open_subpath_without_area(&line, rule));
        let corner = open(vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)]);
        assert!(!fills_nothing(&corner, rule) && !has_open_subpath_without_area(&corner, rule));

        // Divide closes a filled path that has an area or cannot be measured, and cuts with the others.
        let mut invalid = corner.clone();
        invalid.subpaths[0].anchors[1].p.x = f64::NAN;
        assert_eq!(po::try_area(&invalid, rule), Err(po::PathOpsError::NonFinite));
        let mut mixed = PathData::new(vec![invalid.subpaths[0].clone(), corner.subpaths[0].clone()]);
        close_filled(&mut mixed, rule);
        assert_eq!([mixed.subpaths[0].closed, mixed.subpaths[1].closed], [false, true]);

        let point = open(vec![Point::new(5.0, 5.0)]);
        for (what, mut path, closed) in [
            ("a tangle", tangle, true),
            ("a corner", corner, true),
            ("a line", line, false),
            ("a point", point, false),
            ("an invalid point", invalid, false),
        ] {
            close_filled(&mut path, rule);
            assert_eq!(path.subpaths[0].closed, closed, "{what}");
        }
    }

    /// Divide closes a filled contour traced twice only under the fill rule that paints it.
    #[test]
    fn a_filled_contour_traced_twice_is_closed_by_what_its_rule_paints() {
        let corner = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(|(x, y)| Point::new(x, y));
        let twice = PathData::single(SubPath::polyline(&[corner, corner].concat(), false));
        for (rule, closed) in [(FillRule::EvenOdd, false), (FillRule::NonZero, true)] {
            let mut path = twice.clone();
            close_filled(&mut path, rule);
            assert_eq!(path.subpaths[0].closed, closed, "{rule:?}");
            assert_eq!(has_open_subpath_without_area(&twice, rule), !closed, "{rule:?}");

            // The same with each trace a subpath of its own.
            let trace = SubPath::polyline(&corner, false);
            let mut path = PathData::new(vec![trace.clone(), trace]);
            close_filled(&mut path, rule);
            assert_eq!([path.subpaths[0].closed, path.subpaths[1].closed], [closed; 2], "two subpaths, {rule:?}");
        }

        let rule = FillRule::EvenOdd;
        let mut path = PathData::new(vec![SubPath::polyline(&corner, true), SubPath::polyline(&corner, false)]);
        close_filled(&mut path, rule);
        assert_eq!([path.subpaths[0].closed, path.subpaths[1].closed], [true, true]);
        assert_eq!(po::try_area(&path, rule), Ok(0.0));
    }

    /// Divide closes a filled open path with a straight line, whatever handles its end anchors have.
    #[test]
    fn end_handles_of_a_filled_open_path_do_not_bend_its_closing_edge() {
        let mut path = PathData::single(SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), false));
        path.subpaths[0].anchors[0].h_in = Point::new(-10.0, 10.0);
        path.subpaths[0].anchors[2].h_out = Point::new(0.0, 20.0);
        close_filled(&mut path, FillRule::NonZero);
        let closed = &path.subpaths[0];
        assert!(closed.closed && closed.segment_is_line(2), "{closed:?}");
        assert!((po::area(&path, FillRule::NonZero) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn clipped_metadata_requires_overlap_with_a_nearby_result_band() {
        let strip = |x, y, width, rise, height| {
            SubPath::polyline(
                &[Point::new(x, y), Point::new(x + width, y + rise), Point::new(x + width, y + rise + height), Point::new(x, y + height)],
                true,
            )
        };
        let rule = FillRule::NonZero;
        let result = PathData::new(
            [0.0, 5_000.0]
                .into_iter()
                .flat_map(|offset| (0..800).map(move |i| strip(0.0, offset + 3.0 * f64::from(i), 2_000.0, 2_000.0, 2.0)))
                .collect(),
        );
        let gap = PathData::single(strip(1_000.0, 4_500.0, 10.0, 0.0, 0.5));
        assert!(matches!(po::try_boolean(&gap, rule, &result, rule, BoolOp::Intersect, UNITE_RUN_PRECISION), Err(po::PathOpsError::TooComplex)));
        let inside = PathData::single(strip(1_000.0, 1_000.5, 10.0, 10.0, 0.5));
        let outline = UniteOutline { path: &result, contours: OnceCell::new() };
        let node = Node::path(NodeId(1), PathData::default(), Appearance::default());
        let source = |path| UniteSource { node: &node, name: None, clipped: Some((path, rule)) };
        assert!(!outline.contributes(&source(gap)).unwrap());
        assert!(outline.contributes(&source(inside)).unwrap());
    }

    #[test]
    fn clipped_metadata_gap_queries_prune_distant_islands() {
        let side = 32;
        let mut islands = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let (left, top) = (10.0 * f64::from(x), 10.0 * f64::from(y));
                islands.push(UniteContour { operand: 0, subpath: islands.len(), bounds: Rect::new(left, top, left + 4.0, top + 4.0) });
            }
        }
        let index = UniteContourIndex::new(&mut islands).unwrap();
        let mut nearby = Vec::new();
        let mut visited = 0;
        for row in 0..side {
            let y = 10.0 * f64::from(row);
            let gap = Rect::new(5.0, y, 6.0, y + 1.0);
            index.query(
                &mut |bounds| {
                    visited += 1;
                    !bounds.intersect(gap).is_zero_area()
                },
                &mut nearby,
            );
            assert!(nearby.is_empty());

            let island = Rect::new(1.0, y + 1.0, 2.0, y + 2.0);
            index.query(
                &mut |bounds| {
                    visited += 1;
                    !bounds.intersect(island).is_zero_area()
                },
                &mut nearby,
            );
            assert_eq!(nearby.pop().unwrap().subpath, row as usize * side as usize);
            assert!(nearby.is_empty());
        }
        assert!(visited < 2 * islands.len(), "{visited} bounds tested across the grid queries");
    }

    #[test]
    fn discarding_isolated_clips_probes_each_shared_mask_once() {
        let strip = |x, width| {
            PathData::single(SubPath::polyline(
                &[Point::new(x, 0.0), Point::new(x + width, 0.0), Point::new(x + width, 0.5), Point::new(x, 0.5)],
                true,
            ))
        };
        let shared = Arc::new(Clip { path: strip(0.0, 100.0), rule: FillRule::NonZero, nested: true });
        let other = Arc::new(Clip { path: strip(200.0, 100.0), rule: FillRule::NonZero, nested: true });
        let root = Node::path(NodeId(1), strip(0.0, 100.0), Appearance::default());
        let leaves = [(0.0, &shared), (0.0, &shared), (50.0, &shared), (200.0, &other)]
            .into_iter()
            .enumerate()
            .map(|(i, (x, clip))| (Node::path(NodeId(i as u64 + 2), strip(x, 10.0), Appearance::default()), Some(Arc::clone(clip))))
            .collect();
        let mut prepared = [(&root, leaves)];
        let mut probes = HashMap::new();
        discard_isolated_unite_clips(&mut prepared, 1.0, |clip, precision| {
            *probes.entry(std::ptr::from_ref(clip)).or_insert(0) += 1;
            unite_clip_visible(&clip.path, clip.rule, precision)
        });
        assert_eq!(probes, HashMap::from([(Arc::as_ptr(&shared), 1), (Arc::as_ptr(&other), 1)]));
        assert_eq!(prepared[0].1.len(), 4);
        assert!(prepared[0].1.iter().all(|(_, clip)| clip.as_ref().is_some_and(|c| c.path.is_empty())));
    }
}
