//! Arrange Tools (`addon.arrange.*`), a built-in add-on: Arrange in Grid lays the selected objects
//! out in rows and columns, a row or a column; Offset Objects chains them one after another in a
//! row or a column with a set gap, the first staying in place; Swap Objects swaps the places (and sizes) of two;
//! Replace with Top Object puts a copy of the topmost selected object in place of each of the
//! others; and Set Size of Each gives every selected object an exact width and height. Places and
//! sizes are measured and set as `object.setBounds` does. Match Objects gives the other selected
//! objects the size, bounding-box angle and stacking place of one of them. Group Overlapping Objects groups the
//! objects whose visual bounds overlap, Group by Row groups them by the rows (or columns) their
//! visual bounds share, Randomize Opacity gives each selected object a random
//! opacity, and Sort Objects sorts the selected objects by one attribute and gives them another in
//! that order. Mark Bounds of Each ([`marks`]) draws marks on the bounds of each selected object,
//! and Add Artboard Guides puts a rectangular guide around artboards ([`artboard_guides`]).
//! Its submenu (Object › Plug-ins › Arrange Tools), its dialogs and Zoom to Selection (a view
//! command) are the UI's.

mod artboard_guides;
pub mod marks;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::recolor::Rng;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, OrientedBox, Scaling, Selection, SymbolBoxes, TransformedMasks};
use vectorcraft_render::effects::{self, preview::BrushBoxes};

use super::super::appearance::series_children_in_paint_order;
use super::super::colorcmds::{edit_if_changed, prepare_edit_if_changed};
use super::super::edit::selected_roots;
use super::super::graph::{capture_series_object_opacity, series_groups_among};
use super::super::menucmds::whole_or;
use super::super::object::{
    aligned_symbol_transforms, aligned_symbols, bounds_work_limit, check_replacement_copies, choice, ensure_stayed_on_drawing_area,
    in_aligned_compound, keep_aligned_in_with, keep_pixel_aligned_with, keep_symbol_instances_aligned, object_bounds_transform,
    object_bounds_transform_keeping, on_drawing_area, refit_drawn, scaling, snaps_after_edit, transform_node, transform_patterns,
};
use super::super::objects_on_path;
use super::super::textwrap_results::{warn_dropped, with_dropped};
use super::super::typecmd::refresh_bounds_of;
use super::super::{CommandSpec, bad, check_switches, checked_ids_or_selection, cmd, has_doc, has_multi, has_selection, number_or, switch_or};
use crate::{EngineError, Result, Session};

use vectorcraft_addons::arrange::{Sorted, attribute, overlapping, rows_of, scaling_params, with_art_strokes};

/// The largest gap, width or height (pt) the commands take.
const LIMIT: f64 = 1e6;
/// The smallest width or height (pt) Set Size of Each takes.
const LEAST: f64 = 0.001;
/// The most columns Arrange in Grid takes.
const MAX_COLUMNS: u64 = 10_000;
/// The most objects Group Overlapping Objects and Sort Objects look at.
const MAX_OBJECTS: usize = 20_000;
/// The attributes Sort Objects sorts by and gives (`addon.arrange.sort`).
pub const SORT_KEYS: [&str; 7] = ["width", "height", "area", "x", "y", "opacity", "stacking"];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.arrange.grid",
            "Arrange in Grid",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{layout?: \"grid\" (rows and columns) | \"row\" (one row) | \"column\" (one column), columns?: 1..10000 (grid; default ⌈√count⌉; never more than the count), gapX?: pt −1000000..1000000 (10), gapY?: pt −1000000..1000000 (gapX), centerOnArtboard?: false (true: the grid is centred on the artboard under the selection's centre, else the first; false: it starts at the selection's top-left), symbolArtStrokes?: bool (has no effect on moves), patterns?: the Transform Pattern Tiles preference} lay the selected objects (the top-level ones) out in their stacking order from the back, left to right and top to bottom, as one undo step. Each cell is as wide as the widest object in its column and as tall as the tallest in its row, each object is centred in its cell, and everything is measured by visual bounds (strokes and effects as drawn) → {count}",
            has_selection,
            grid
        ),
        cmd!(
            "addon.arrange.offset",
            "Offset Objects",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{direction?: \"row\" (left to right) | \"column\" (top to bottom) (\"row\"), gap?: pt −1000000..1000000 (10; negative: the objects overlap), order?: \"stacking\" (stacking order, from the back) | \"position\" (by left edge in a row, by top edge in a column; equal edges keep their stacking order) (\"stacking\"), reverse?: false (true: the order runs the other way), symbolArtStrokes?: bool (has no effect on moves), patterns?: the Transform Pattern Tiles preference} chain the selected objects (the top-level ones) one after another in that order, as one undo step: the first stays where it is, and each later one moves only along the direction, so that its left (top) edge is `gap` past the right (bottom) edge of the one before it; its place across the direction stays. An object aligned to the pixel grid snaps to it after it moves, so the gap before it can differ from `gap`, and the next one starts from where it snapped. An Objects on Path group is measured with its members put back on the path after it moves. Everything is measured by visual bounds (strokes and effects as drawn; a clipping group by its mask). A run that moves nothing makes no step → {count}",
            has_multi,
            offset
        ),
        cmd!(
            "addon.arrange.swap",
            "Swap Objects",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{size?: false (true: each also takes the other's width and height), scaleStrokes?: the Scale Strokes & Effects preference, symbolArtStrokes?: bool (as object.scale), corners?: the Scale Corners preference, patterns?: the Transform Pattern Tiles preference} swap the places (bounds centres) of the two selected objects, measured as object.setBounds measures them (Use Preview Bounds), as one undo step. Off unless exactly two objects are selected",
            exactly_two,
            swap
        ),
        cmd!(
            "addon.arrange.replace",
            "Replace with Top Object",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{fit?: \"keep\" (the copy keeps its size) | \"bounds\" (scaled to the replaced object's width and height) | \"proportional\" (scaled to fit inside them, in proportion) (\"keep\"), scaleStrokes?: the Scale Strokes & Effects preference, symbolArtStrokes?: bool (as object.scale), corners?: the Scale Corners preference, patterns?: the Transform Pattern Tiles preference, keep?: false (true: the replaced objects stay, under their copies)} put a copy of the topmost selected object centred on each of the other selected objects, in that object's place in the stacking order, as one undo step; sizes and centres are measured as object.setBounds measures them, and the copies are selected. With \"bounds\" or \"proportional\" it is refused when the exact bounds of a selected object exceed the measuring work limit. An error when the copies after the first, and the copies of opacity masks that objects in the first share, would hold more than 250,000 objects in all, the art of their opacity masks included → {ids}",
            has_multi,
            replace
        ),
        cmd!(
            "addon.arrange.size",
            "Set Size of Each",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{width?: pt, height?: pt (at least one; each 0.001..1000000), proportional?: false (with only one of them given, the other follows in proportion; else it stays), reference?: 0..8 (the 9-point grid row by row from the top-left; 4, the centre: the point of each object that stays put), scaleStrokes?: the Scale Strokes & Effects preference, symbolArtStrokes?: bool (as object.scale), corners?: the Scale Corners preference, patterns?: the Transform Pattern Tiles preference} give each selected object (the top-level ones) that width and height, measured as object.setBounds measures them (Use Preview Bounds), as one undo step → {count}",
            has_selection,
            size
        ),
        cmd!(
            "addon.arrange.match",
            "Match Objects",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{source?: \"key\" (the key object, select.key) | \"top\" (the frontmost selected object) | \"bottom\" (the backmost) (default: the key object when the selection has one, else \"top\"), size?: \"none\" | \"width\" (each target takes the source's width, its height following in proportion) | \"height\" (the source's height, the width following in proportion) | \"both\" (the source's width and height, each on its own) (\"none\"), rotate?: false (true: each target takes the source's bounding-box angle, measured counter-clockwise, turning the shorter way, at most 180°), stacking?: false (true: the targets go directly above the source in the stacking order, in its layer or group, in the order they had), reference?: 0..8 (the 9-point grid row by row from the top-left; 4, the center: the point of each target that stays put as it is sized and turned), scaleStrokes?: the Scale Strokes & Effects preference, symbolArtStrokes?: bool (as object.scale), corners?: the Scale Corners preference, patterns?: the Transform Pattern Tiles preference (at least one of size, rotate and stacking)} make the other selected objects (the top-level ones, at most 20000) match the source, which stays as it is, as one undo step (none when nothing changes). Sizes are measured and set as object.setBounds measures them (Use Preview Bounds), each in the object's own bounding-box frame after it is turned, with no smallest scale. The side that follows in proportion follows the object's box before the match. Art that is aligned to the pixel grid is measured before it snaps. A size that a target has no width or height to take, or that a stroke or an effect that does not scale keeps it from reaching, is refused, as are a size when the exact bounds of the source or a target exceed the measuring work limit and a stacking match whose targets are not already directly above the source and that would move a clipping path, restack into or out of a locked layer or group, take a target out of the blend input it is in (to restack the blend itself, select the whole blend), put a target where the Layers panel can't (a blend's inputs, for one) or move Live Paint art; a turned target with a live effect that moves it keeps its measured reference point in place, and with Use Preview Bounds, for a target the match turns that carries a visible geometry or 3D effect or a live compound shape on itself or inside it, or a visible geometry or 3D effect in a placed symbol's art, the match is refused when pixel snapping would move that target's reference point or change a dimension it was asked to match, as it is for a turned target that is pixel-aligned, is a path of a pixel-aligned compound path, or holds pixel-aligned art or an instance of a pixel-aligned symbol, with or without Use Preview Bounds; to match places, use object.align {to: \"key\"} → {source, count, warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            has_multi,
            match_objects
        ),
        cmd!(
            "addon.arrange.groupOverlapping",
            "Group Overlapping Objects",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{} group the selected objects (the top-level ones, at most 20000) wherever their visual bounds overlap or touch, chains included (when A overlaps B and B overlaps C, all three go in one group), as one undo step. Hidden members of a group don't count. The source image of an Image Trace object in the selection is an error. Only objects in the same layer or group are grouped together, objects that overlap nothing stay as they are, and each new group goes where its frontmost member was in the stacking order; the new groups and the objects left alone stay selected → {groups: [id…], grouped (how many objects went into groups)}",
            has_multi,
            group_overlapping
        ),
        cmd!(
            "addon.arrange.groupRows",
            "Group by Row",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{direction?: \"row\" (objects whose vertical extents overlap) | \"column\" (objects whose horizontal extents overlap) (\"row\" when omitted; null is invalid)} group the selected objects (the top-level ones, at most 20000) into one group for each row (column), as one undo step. Parameters must be an object. An object joins a row when its visual bounds overlap the row's extent across it. Measurement includes strokes, the art that brushes draw along them, and vector effects, measures a clipping group by its mask, leaves out hidden members of a group, and excludes raster effects such as shadows, glows, and blurs, except those in the art of a brush. Extents that only touch stay apart, and an object that overlaps two rows joins them into one. Only objects in the same layer or group and on the same artboard (the one holding the object's center, else the one it overlaps most) share a row. Objects outside all artboards, locked or hidden objects, clipping masks, layers, and sublayers stay in place. Every grouping candidate must have a parent that is a layer or group. The command rejects selections containing editable live blend keys, direct children of Shaper groups, live compound shapes, Objects on Path groups, or Live Paint groups, the source image of an Image Trace object, and any descendants of live graphs. Complete live groups and graphs can be grouped with other artwork. An object alone in its row stays as it is, and each new group goes where its frontmost member was in the stacking order; the new groups (top to bottom, or left to right) and the objects left alone stay selected. A run with no row of two or more objects makes no step → {groups: [id…], grouped (how many objects went into groups)}",
            has_multi,
            group_rows
        ),
        cmd!(
            "addon.arrange.randomizeOpacity",
            "Randomize Opacity",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{min?: % 0..100 (30), max?: % 0..100 (100; not less than min), seed?: whole number (0; the same seed, objects and range give the same opacities), ids?: [id…] (default: the selection)} give each selected object (the top-level ones) its own opacity, picked at random and evenly from min to max, as one undo step (none when no opacity changes); it is the object's opacity, as the Transparency panel sets it. On paths directly in a graph series whose opacity changes, the graph stores the opacity and blend mode of the frontmost of them for its next redraw, and on a series group, the group's own (docs/mcp.md) → {count}",
            has_selection,
            randomize_opacity
        ),
        cmd!(
            "addon.arrange.sort",
            "Sort Objects",
            ["Object", "Plug-ins", "Arrange Tools"],
            None,
            "{by?: \"width\" | \"height\" | \"area\" (width × height) | \"x\" (left edge) | \"y\" (top edge) | \"opacity\" (%) | \"stacking\" (stacking order, from the back) (\"area\"), apply?: one of the same (\"stacking\"), order?: \"ascending\" (small to large) | \"descending\" (large to small) | \"random\" (\"ascending\"), distribute?: false (true: the values step evenly from the smallest to the largest; false: the objects trade the values they have), seed?: whole number (0; the order \"random\" picks), scaleStrokes?: the Scale Strokes & Effects preference (width, height and area), symbolArtStrokes?: bool (as object.scale), corners?: the Scale Corners preference, patterns?: the Transform Pattern Tiles preference, ids?: [id…] (default: the selection)} sort the selected objects (the top-level ones, at most 20000) by the attribute `by` and give them the values of `apply` in that order, as one undo step: the first in order gets the smallest value. Sizes and places are measured and set as object.setBounds measures them (Use Preview Bounds), a width, height or area about each object's centre (an area in proportion); stacking order always trades places, and only among the objects in the same layer or group. With apply \"opacity\", on paths directly in a graph series whose opacity changes, the graph stores the opacity and blend mode of the frontmost of them for its next redraw, and on a series group, the group's own (docs/mcp.md). A run that changes nothing makes no step → {count}",
            has_multi,
            sort
        ),
    ]
    .into_iter()
    .chain(artboard_guides::specs())
    .chain(marks::specs())
    .collect()
}

/// Exactly two objects are selected (Swap Objects).
fn exactly_two(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    let n = selected_roots(s).map_err(|e| e.to_string())?.len();
    if n == 2 { Ok(()) } else { Err("select exactly two objects".into()) }
}

/// Number param `key` (`default` when left out) within `lo..=hi`.
fn number_in(p: &Value, key: &str, default: f64, (lo, hi): (f64, f64), cmd: &str) -> Result<f64> {
    let v = number_or(p, key, default, cmd)?;
    if (lo..=hi).contains(&v) { Ok(v) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// Whole-number param `key` within `lo..=hi`, `None` when left out.
pub(super) fn whole_in(p: &Value, key: &str, (lo, hi): (u64, u64), cmd: &str) -> Result<Option<u64>> {
    let Some(v) = p.get(key).filter(|v| !v.is_null()) else { return Ok(None) };
    let n = v.as_u64().ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number")))?;
    if (lo..=hi).contains(&n) { Ok(Some(n)) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// A width or height param of Set Size of Each, `None` when left out.
fn size_param(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    p.get(key).filter(|v| !v.is_null()).map(|_| number_in(p, key, 0.0, (LEAST, LIMIT), cmd)).transpose()
}

/// `object.setBounds` params that centre an object on `at`, with Scale Strokes & Effects `strokes`,
/// Scale Corners `corners` and, when given, a width and height.
fn place(at: Point, size: Option<(f64, f64)>, strokes: bool, corners: bool) -> Value {
    let mut q = json!({ "x": at.x, "y": at.y, "reference": 4, "strokes": strokes, "corners": corners });
    if let Some((w, h)) = size {
        q["width"] = json!(w);
        q["height"] = json!(h);
    }
    q
}

/// Transform each object of `xfs` by its own transform as undo step `label`, strokes and effects
/// scaling with Scale Strokes & Effects `strokes`, corners with Scale Corners `corners`, pattern
/// tiles as the command's params `p` or Transform Pattern Tiles say. When every transform is
/// (within rounding) the identity, nothing changes.
fn transform_each(s: &mut Session, label: &str, p: &Value, strokes: bool, corners: bool, xfs: &[(NodeId, Affine)]) -> Result<()> {
    let still = |xf: &Affine| xf.as_coeffs().iter().zip(Affine::IDENTITY.as_coeffs()).all(|(a, b)| (a - b).abs() <= 1e-9);
    if xfs.iter().all(|(_, xf)| still(xf)) {
        return Ok(());
    }
    let p = scaling_params(p, strokes, corners);
    let ids: Vec<NodeId> = xfs.iter().map(|(id, _)| *id).collect();
    let mut sc = scaling(s, &p);
    sc.patterns = transform_patterns(s, &p, &ids)?;
    s.edit_with_mesh_transforms(label, |d, _, record| {
        let on_area_before = on_drawing_area(d, &ids);
        let placements = d.corner_placements(ids.iter().copied());
        let mut masks = TransformedMasks::default();
        for (id, xf) in xfs {
            if let Some(n) = d.node_mut(*id) {
                if let Some(placement) = placements.get(id) {
                    n.start_corner_axes(*placement, Some((*xf, sc.repeater_extent)));
                }
                transform_node(n, *xf, sc, true, &mut masks);
                record(*id, *xf, sc);
            }
        }
        ensure_stayed_on_drawing_area(d, &on_area_before)?;
        Ok(())
    })
}

/// The `scaleStrokes` param, else the Scale Strokes & Effects preference. The value joins the
/// command's journal entry, so replaying it scales the same way whatever the preference is then.
fn scale_strokes(s: &mut Session, p: &Value, cmd: &str) -> Result<bool> {
    let on = switch_or(p, "scaleStrokes", s.prefs.scale_strokes, cmd)?;
    s.note_journal("scaleStrokes", json!(on));
    Ok(on)
}

/// The `corners` value of a replayed journal entry, else the Scale Corners preference. The value
/// joins the command's journal entry, so replaying it scales corners the same way.
fn scale_corners(s: &mut Session, p: &Value, cmd: &str) -> Result<bool> {
    let on = switch_or(p, "corners", s.prefs.scale_corners, cmd)?;
    s.note_journal("corners", json!(on));
    Ok(on)
}

/// The box of object `id` as `object.setBounds` measures it. Past the measuring work limit it is an
/// estimate, which can place an object; [`exact_box`] measures a size for another object.
fn box_of(s: &Session, id: NodeId) -> Result<OrientedBox> {
    s.transform_box(&[id]).ok_or_else(no_bounds)
}

/// The box of object `id`, or `None` when it has none, for command `cmd` to size another object by.
/// An object whose box can only be estimated is an error.
fn exact_box(s: &Session, id: NodeId, cmd: &str) -> Result<Option<OrientedBox>> {
    effects::preview::checked_oriented_bounds_with(&s.doc()?.doc, &[id], s.bounds_measure()).map_err(|_| bounds_work_limit(cmd))
}

fn no_bounds() -> EngineError {
    EngineError::Other("no bounds".into())
}

fn grid(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.grid";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let layout = choice(p, C, "layout", &["grid", "row", "column"])?.unwrap_or("grid");
    let columns = whole_in(p, "columns", (1, MAX_COLUMNS), C)?;
    let gap_x = number_in(p, "gapX", 10.0, (-LIMIT, LIMIT), C)?;
    let gap_y = number_in(p, "gapY", gap_x, (-LIMIT, LIMIT), C)?;
    let center = switch_or(p, "centerOnArtboard", false, C)?;
    let roots = selected_roots(s)?;
    let d = &s.doc()?.doc;
    let brushes = BrushBoxes::default();
    let items: Vec<(NodeId, Rect)> =
        roots.iter().filter_map(|id| Some((*id, effects::preview::shown_bounds_of(d, &brushes, &[*id], true)?))).collect();
    let Some(all) = items.iter().map(|(_, b)| *b).reduce(|a, b| a.union(b)) else { return Ok(json!({ "count": 0 })) };
    let n = items.len();
    let cols = match layout {
        "row" => n,
        "column" => 1,
        _ => columns.map_or_else(|| (n as f64).sqrt().ceil() as usize, |c| usize::try_from(c).unwrap_or(n)),
    }
    .clamp(1, n);
    let mut widths = vec![0.0_f64; cols];
    let mut heights = vec![0.0_f64; n.div_ceil(cols)];
    for (i, (_, b)) in items.iter().enumerate() {
        if let Some(w) = widths.get_mut(i % cols) {
            *w = w.max(b.width());
        }
        if let Some(h) = heights.get_mut(i / cols) {
            *h = h.max(b.height());
        }
    }
    let total = |sizes: &[f64], gap: f64| sizes.iter().sum::<f64>() + gap * sizes.len().saturating_sub(1) as f64;
    let origin = if center {
        let board = d.artboards.get(d.artboard_at(all.center()).unwrap_or(0)).map_or(all, |a| a.rect);
        Point::new(board.center().x - total(&widths, gap_x) / 2.0, board.center().y - total(&heights, gap_y) / 2.0)
    } else {
        Point::new(all.x0, all.y0)
    };
    // The middle of each column (row): the sizes and gaps before it, and half its own size.
    let middles = |sizes: &[f64], gap: f64, from: f64| -> Vec<f64> {
        sizes
            .iter()
            .scan(from, |at, size| {
                let mid = *at + size / 2.0;
                *at += size + gap;
                Some(mid)
            })
            .collect()
    };
    let (xs, ys) = (middles(&widths, gap_x, origin.x), middles(&heights, gap_y, origin.y));
    let xfs: Vec<(NodeId, Affine)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, (id, b))| Some((*id, Affine::translate(Point::new(*xs.get(i % cols)?, *ys.get(i / cols)?) - b.center()))))
        .collect();
    transform_each(s, "Arrange in Grid", p, false, s.prefs.scale_corners, &xfs)?;
    Ok(json!({ "count": n }))
}

fn offset(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.offset";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let row = choice(p, C, "direction", &["row", "column"])?.unwrap_or("row") == "row";
    let gap = number_in(p, "gap", 10.0, (-LIMIT, LIMIT), C)?;
    let by_position = choice(p, C, "order", &["stacking", "position"])?.unwrap_or("stacking") == "position";
    let reverse = switch_or(p, "reverse", false, C)?;
    let roots = selected_roots(s)?;
    let d = &s.doc()?.doc;
    // The objects in stacking order from the back, each with its leading and trailing edge along the direction.
    let brushes = BrushBoxes::default();
    let mut items: Vec<(NodeId, f64, f64)> = roots
        .iter()
        .filter_map(|id| {
            let b = effects::preview::shown_bounds_of(d, &brushes, &[*id], true)?;
            Some(if row { (*id, b.x0, b.x1) } else { (*id, b.y0, b.y1) })
        })
        .collect();
    if by_position {
        items.sort_by(|a, b| a.1.total_cmp(&b.1));
    }
    if reverse {
        items.reverse();
    }
    // The first stays; each later one starts `gap` past where the one before it now ends.
    let mut end: Option<f64> = None;
    let mut moves = false;
    for &(_, start, finish) in &items {
        let shift = end.map_or(0.0, |e| e + gap - start);
        moves |= shift.abs() > 1e-9;
        end = Some(finish + shift);
    }
    if !moves {
        return Ok(json!({ "count": items.len() }));
    }
    let p = scaling_params(p, false, s.prefs.scale_corners);
    let ids: Vec<NodeId> = items.iter().map(|(id, _, _)| *id).collect();
    let mut sc = scaling(s, &p);
    sc.patterns = transform_patterns(s, &p, &ids)?;
    let last = items.len().saturating_sub(1);
    let natural = aligned_symbol_transforms(&s.doc()?.doc);
    let mut placements = Vec::with_capacity(items.len());
    let ((), edited) = prepare_edit_if_changed(s, |before, d| {
        let on_area_before = on_drawing_area(d, &ids);
        // Each one is moved (a pixel-aligned object snaps as it moves) and measured again, so the
        // next one starts from where the one before it ends up.
        let mut end: Option<f64> = None;
        let mut changed = false;
        // One copy of the document, made at the first Objects on Path group, to measure the groups on.
        let mut scratch: Option<Document> = None;
        let (mut masks, mut snapped_masks) = (TransformedMasks::default(), TransformedMasks::default());
        for (i, &(id, start, finish)) in items.iter().enumerate() {
            let shift = end.map_or(0.0, |e| e + gap - start);
            if shift.abs() <= 1e-9 {
                placements.push((id, Affine::IDENTITY));
                end = Some(finish);
                continue;
            }
            let xf = Affine::translate(if row { Vec2::new(shift, 0.0) } else { Vec2::new(0.0, shift) });
            if let Some(n) = d.node_mut(id) {
                transform_node(n, xf, sc, true, &mut masks);
                placements.push((id, xf));
            }
            keep_symbol_instances_aligned(d, id, &natural, &mut snapped_masks);
            changed |= before.node(id) != d.node(id);
            if i < last {
                // The edge of an Objects on Path group is measured as the edit leaves it, with its
                // members back on the path and on the pixel grid, on a copy: the edit places them.
                let groups = objects_on_path::groups_in(d, id);
                let m: &Document = if groups.is_empty() {
                    d
                } else {
                    let c = scratch.get_or_insert_with(|| d.clone());
                    if let (Some(n), Some(slot)) = (d.node(id), c.node_mut(id)) {
                        *slot = n.clone();
                    }
                    let placed = objects_on_path::place_groups(c, &groups);
                    if !placed.is_empty() {
                        keep_aligned_in_with(c, &placed, &natural);
                    }
                    c
                };
                let now = effects::preview::shown_bounds_of(m, &brushes, &[id], true).map(|b| if row { b.x1 } else { b.y1 });
                end = Some(now.unwrap_or(finish + shift));
            }
        }
        ensure_stayed_on_drawing_area(d, &on_area_before)?;
        Ok(((), changed))
    })?;
    if let Some(doc) = edited {
        s.edit_with_mesh_transforms("Offset Objects", |d, _, record| {
            *d = doc;
            for (id, xf) in placements {
                record(id, xf, sc);
            }
            Ok(())
        })?;
    }
    Ok(json!({ "count": items.len() }))
}

fn swap(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.swap";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let size = switch_or(p, "size", false, C)?;
    let strokes = scale_strokes(s, p, C)?;
    let corners = scale_corners(s, p, C)?;
    let roots = selected_roots(s)?;
    let &[a, b] = roots.as_slice() else { return Err(bad(C, "select exactly two objects")) };
    let measure = |id| if size { exact_box(s, id, C)?.ok_or_else(no_bounds) } else { box_of(s, id) };
    let (ba, bb) = (measure(a)?, measure(b)?);
    let to = |o: &OrientedBox| with_art_strokes(p, place(o.center(), size.then(|| (o.rect.width(), o.rect.height())), strokes, corners));
    let xfs = [(a, object_bounds_transform(s, &to(&bb), a)?), (b, object_bounds_transform(s, &to(&ba), b)?)];
    transform_each(s, "Swap Objects", p, strokes, corners, &xfs)?;
    Ok(json!({}))
}

/// An error when `count` copies of object `top` would hold too many objects ([`check_replacement_copies`]).
fn check_replacements(d: &Document, top: NodeId, count: usize) -> Result<()> {
    let Some(n) = d.node(top) else { return Ok(()) };
    check_replacement_copies(n, count)
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.replace";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let fit = choice(p, C, "fit", &["keep", "bounds", "proportional"])?.unwrap_or("keep");
    let strokes = scale_strokes(s, p, C)?;
    let corners = scale_corners(s, p, C)?;
    let keep = switch_or(p, "keep", false, C)?;
    let roots = selected_roots(s)?;
    let Some((&top, others)) = roots.split_last().filter(|(_, others)| !others.is_empty()) else {
        return Err(bad(C, "select at least two objects"));
    };
    // A copy that keeps its size only needs the places, which an estimate gives as for a move.
    let measure = |id: NodeId| if fit == "keep" { Ok(s.transform_box(&[id])) } else { exact_box(s, id, C) };
    let tb = measure(top)?.ok_or_else(no_bounds)?;
    let (tw, th) = (tb.rect.width(), tb.rect.height());
    let mut xfs = Vec::with_capacity(others.len());
    for &id in others {
        let Some(b) = measure(id)? else { continue };
        let (w, h) = (b.rect.width(), b.rect.height());
        let size = match fit {
            "bounds" => Some((w, h)),
            // The smaller of the two scales that fit; a side the copy doesn't have doesn't count.
            "proportional" => {
                [(w, tw), (h, th)].into_iter().filter(|(_, t)| *t > 1e-9).map(|(v, t)| v / t).reduce(f64::min).map(|k| (tw * k, th * k))
            }
            _ => None,
        };
        xfs.push((id, object_bounds_transform(s, &with_art_strokes(p, place(b.center(), size, strokes, corners)), top)?));
    }
    check_replacements(&s.doc()?.doc, top, xfs.len())?;
    let p = scaling_params(p, strokes, corners);
    let mut sc = scaling(s, &p);
    sc.patterns = transform_patterns(s, &p, &[top])?;
    let ids = s.edit_keeping_template_sources("Replace with Top Object", others, |d, sel| {
        // The label of a smart connector is copied with it, above each copy.
        let parts: Vec<Arc<Node>> =
            crate::cmd::connector::with_labels(d, &[top]).into_iter().filter_map(|id| d.node(id).cloned().map(Arc::new)).collect();
        if parts.is_empty() {
            return Ok(vec![]);
        }
        let mut items = Vec::with_capacity(xfs.len());
        for (id, xf) in &xfs {
            let mut copies = d.reid_connector_parts(&parts);
            for c in &mut copies {
                // Pixel-aligned shapes snap after the check of the connector ends: a connector follows the snap.
                let (sc, mut masks) = (sc.for_edit(), TransformedMasks::default());
                c.transform_with(*xf, sc, &mut masks);
                d.release_moved_connector_ends(c);
                keep_pixel_aligned_with(c, sc, &mut masks);
            }
            items.push((*id, copies));
        }
        // The copies of the top object are the result; their labels are not selected with them.
        let out: Vec<NodeId> = items.iter().filter_map(|(_, c)| c.first().map(|n| n.id)).collect();
        // A replaced connector's label goes with it where its copy brings a label of its own.
        let replaced: Vec<NodeId> = xfs.iter().map(|(id, _)| *id).collect();
        let old_labels: Vec<NodeId> =
            if !keep && parts.len() > 1 { crate::cmd::connector::with_labels(d, &replaced).split_off(replaced.len()) } else { vec![] };
        d.insert_beside(items, !keep)?;
        for label in old_labels {
            if d.node(label).is_some() {
                d.remove(label)?;
            }
        }
        refresh_bounds_of(d, &out);
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn size(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.size";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let width = size_param(p, "width", C)?;
    let height = size_param(p, "height", C)?;
    if width.is_none() && height.is_none() {
        return Err(bad(C, "give `width` or `height`"));
    }
    let proportional = switch_or(p, "proportional", false, C)?;
    let reference = whole_in(p, "reference", (0, 8), C)?.unwrap_or(4);
    let strokes = scale_strokes(s, p, C)?;
    let corners = scale_corners(s, p, C)?;
    let q = json!({ "reference": reference, "strokes": strokes, "corners": corners, "proportional": proportional && (width.is_none() || height.is_none()) });
    let mut q = with_art_strokes(p, q);
    if let Some(w) = width {
        q["width"] = json!(w);
    }
    if let Some(h) = height {
        q["height"] = json!(h);
    }
    let mut xfs = vec![];
    for id in selected_roots(s)? {
        if s.transform_box(&[id]).is_some() {
            xfs.push((id, object_bounds_transform(s, &q, id)?));
        }
    }
    transform_each(s, "Set Size of Each", p, strokes, corners, &xfs)?;
    Ok(json!({ "count": xfs.len() }))
}

/// The source Match Objects matches `roots` (the selected roots, in stacking order) to, from its
/// `source` param: the selected root that is the key object or holds it, the frontmost or the backmost.
fn match_source(s: &Session, p: &Value, roots: &[NodeId], cmd: &str) -> Result<NodeId> {
    let st = s.doc()?;
    let key = st.selection.key.and_then(|k| st.doc.ancestry(k)).and_then(|up| roots.iter().copied().find(|id| up.contains(id)));
    let picked = match choice(p, cmd, "source", &["key", "top", "bottom"])? {
        Some("key") => Some(key.ok_or_else(|| bad(cmd, "no key object: set one with select.key"))?),
        Some("bottom") => roots.first().copied(),
        Some(_) => roots.last().copied(),
        None => key.or_else(|| roots.last().copied()),
    };
    picked.ok_or_else(|| bad(cmd, "select at least two objects"))
}

/// Whether `targets` (in stacking order) are directly above `source` in its layer or group, in that order.
fn stacked_above(d: &vectorcraft_doc::Document, source: NodeId, targets: &[NodeId]) -> bool {
    let paths = d.index_paths(targets.iter().copied().chain([source]));
    let Some((&at, up)) = paths.get(&source).and_then(|p| p.split_last()) else { return false };
    targets.iter().enumerate().all(|(i, id)| paths.get(id).and_then(|p| p.split_last()) == Some((&(at + 1 + i), up)))
}

fn match_objects(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.match";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let size = choice(p, C, "size", &["none", "width", "height", "both"])?.unwrap_or("none");
    let rotate = switch_or(p, "rotate", false, C)?;
    let stacking = switch_or(p, "stacking", false, C)?;
    let reference = whole_in(p, "reference", (0, 8), C)?.unwrap_or(4);
    let strokes = scale_strokes(s, p, C)?;
    let corners = scale_corners(s, p, C)?;
    let patterns = switch_or(p, "patterns", s.prefs.transform_pattern_tiles, C)?;
    if size == "none" && !rotate && !stacking {
        return Err(bad(C, "give `size`, `rotate` or `stacking`"));
    }
    let roots = selected_roots(s)?;
    if roots.len() > MAX_OBJECTS {
        return Err(bad(C, "too many objects selected (at most 20000)"));
    }
    let source = match_source(s, p, &roots, C)?;
    let targets: Vec<NodeId> = roots.iter().copied().filter(|id| *id != source).collect();
    if targets.is_empty() {
        return Err(bad(C, "select at least two objects"));
    }
    // Only sizing measures the source; a stacking or rotate match doesn't need its bounds.
    let (w, h) = if size == "none" {
        (0.0, 0.0)
    } else {
        let sb = exact_box(s, source, C)?.ok_or_else(no_bounds)?;
        (sb.rect.width(), sb.rect.height())
    };
    let wanted = match size {
        "width" if w < LEAST => return Err(bad(C, "the source object has no width")),
        "height" if h < LEAST => return Err(bad(C, "the source object has no height")),
        "both" if w < LEAST || h < LEAST => return Err(bad(C, "the source object has no width or no height")),
        "width" => Some(json!({ "width": w, "proportional": true })),
        "height" => Some(json!({ "height": h, "proportional": true })),
        "both" => Some(json!({ "width": w, "height": h })),
        _ => None,
    };
    let angle = s.doc()?.doc.bbox_angle(&[source]);
    let mut xfs = Vec::with_capacity(targets.len());
    let mut unchanged = vec![source];
    // Where each turned target's reference point is before the match; it stays there.
    let mut pinned: HashMap<NodeId, Point> = HashMap::new();
    // The turned targets whose reference point is checked after pixel snapping.
    let mut checked: HashMap<NodeId, Point> = HashMap::new();
    // The targets sized by the width of their brushed strokes, whose brush art misses the size.
    let mut by_strokes: HashSet<NodeId> = HashSet::new();
    let symbols = if rotate { aligned_symbols(&s.doc()?.doc) } else { HashMap::new() };
    let still = |xf: &Affine| xf.as_coeffs().iter().zip(Affine::IDENTITY.as_coeffs()).all(|(a, b)| (a - b).abs() <= 1e-9);
    for &id in &targets {
        let turn = if rotate { craft_geom::normalize_deg(angle - s.doc()?.doc.bbox_angle(&[id])) } else { 0.0 };
        let measured = if wanted.is_some() { exact_box(s, id, C)? } else { s.transform_box(&[id]) };
        let Some(b) = measured else {
            if wanted.is_some() {
                return Err(bad(C, format!("object {} has no bounds to size", id.0)));
            }
            if turn.abs() > 1e-9 {
                return Err(bad(C, format!("object {} has no bounds to rotate", id.0)));
            }
            unchanged.push(id);
            continue;
        };
        let mut xf = Affine::IDENTITY;
        if let Some(q) = &wanted {
            let mut q = with_art_strokes(p, q.clone());
            q["reference"] = json!(reference);
            q["strokes"] = json!(strokes);
            q["corners"] = json!(corners);
            // Any scale the source's size asks for, however small.
            xf = object_bounds_transform_keeping(s, &q, id, 0.0)?;
        }
        // Rotation and the fit below keep the reference point in place.
        let at = b.to_doc() * craft_geom::reference_point(b.rect, reference as usize);
        let turned = Affine::rotate_about(-turn.to_radians(), at);
        if turn.abs() > 1e-9 {
            xf = turned * xf;
            let preview = s.bounds_measure().preview;
            let d = &s.doc()?.doc;
            let boxes = d.symbol_boxes();
            let reshaped = preview && d.node(id).is_some_and(|n| effects::preview::draws_geometry(&boxes, n));
            // The nib and the copies of a brush do not all turn with the path either.
            if reshaped || preview && d.node(id).is_some_and(|n| effects::preview::shows_brush_art(&boxes, n)) {
                pinned.insert(id, at);
            }
            // Pixel snapping after the turn can move a pixel-aligned target: its point is checked
            // too, but not put back, since that would move its aligned art off the grid.
            // A path of a pixel-aligned compound path moves with it as that snaps.
            let snaps = d.node(id).is_some_and(|n| snaps_after_edit(n, &symbols));
            if reshaped || snaps || d.index_path(id).is_some_and(|at| in_aligned_compound(d, &at)) {
                checked.insert(id, at);
            }
        }
        if wanted.is_some() {
            let art_strokes = p.get("symbolArtStrokes").and_then(Value::as_bool);
            let fit = Fit { at, refi: reference as usize, goal: match_goal(size, (w, h), b.rect), strokes, corners, art_strokes, by_strokes: false };
            let mut fitted = fit_turned(s, id, (xf, turned), fit, C)?;
            // The copies of a scatter brush change the size in steps, which can miss the size wanted.
            // The stroke then takes that size, and its own reference point stays in place.
            if fitted.is_none()
                && let Some(b) = stroke_box(&s.doc()?.doc, id, s.bounds_measure())
            {
                let at = b.to_doc() * craft_geom::reference_point(b.rect, reference as usize);
                let fit = Fit { at, goal: match_goal(size, (w, h), b.rect), by_strokes: true, ..fit };
                fitted = fit_turned(s, id, (xf, turned), fit, C)?;
                by_strokes.insert(id);
                pinned.remove(&id);
                if let Some(point) = checked.get_mut(&id) {
                    *point = at;
                }
            }
            xf = fitted.ok_or_else(|| bad(C, format!("object {} can't take the requested size", id.0)))?;
        }
        if still(&xf) {
            unchanged.push(id);
        } else {
            xfs.push((id, xf));
        }
    }
    let restack = stacking && !stacked_above(&s.doc()?.doc, source, &targets);
    let (mut placed, mut left) = (vec![], vec![]);
    if restack {
        let d = &s.doc()?.doc;
        // A clip group's or clipping layer's actual clipping path stays in place.
        let mut clips = vectorcraft_doc::ClippingPathCache::default();
        let is_clip = |id: &NodeId| d.parent_of(*id).and_then(|p| clips.get(d, p)) == Some(*id);
        if targets.iter().any(is_clip) {
            return Err(bad(C, "a clipping path can't change its place in the stacking order"));
        }
        let parent = d.parent_of(source);
        // Each target leaves its own container, so a target's locked container refuses too.
        let locked = |p: Option<NodeId>| p.is_some_and(|p| crate::cmd::layer::locked_within(d, p));
        if locked(parent) || targets.iter().any(|t| locked(d.parent_of(*t))) {
            return Err(bad(C, "the layer or group is locked"));
        }
        // A blend's input objects, and art inside them, stay in the blend: the whole blend can still be
        // restacked, and art can still move within the blend's input it is in.
        let is_blend = |a: &NodeId| d.node(*a).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }));
        let destination = parent.and_then(|p| d.ancestry(p)).unwrap_or_default();
        let leaves_blend = |t: &NodeId| {
            let chain = d.ancestry(*t).unwrap_or_default();
            chain.windows(2).filter(|w| is_blend(&w[0])).any(|w| !destination.windows(2).any(|v| v == w))
        };
        if targets.iter().any(leaves_blend) {
            return Err(bad(C, "a blend's input objects can't leave their blend input: to restack the blend, select the whole blend"));
        }
        // Live Paint art is rebuilt from its paths when they move: Match Objects leaves it in place.
        let in_live_paint =
            |id: NodeId| d.ancestry(id).unwrap_or_default().iter().any(|a| d.node(*a).is_some_and(vectorcraft_tools::builder::is_live_paint));
        if parent.is_some_and(in_live_paint) || targets.iter().any(|t| d.parent_of(*t).is_some_and(in_live_paint)) {
            return Err(bad(C, "Live Paint art can't be restacked here: use the Layers panel"));
        }
        // The source's container takes each target only as the Layers panel would (not a blend's inputs).
        if let Some(n) = targets.iter().filter_map(|id| d.node(*id)).find(|n| !crate::cmd::layer::accepts(d, parent, n)) {
            return Err(bad(C, format!("{} can't go beside the source object", n.display_name())));
        }
        if let Some(what) = targets.iter().filter_map(|id| d.node(*id)).find_map(|n| crate::cmd::intertwine::refused_in(d, parent, n)) {
            return Err(bad(C, format!("{what} can't be intertwined")));
        }
        placed = crate::cmd::intertwine::Placed::leaving(d, &targets, parent);
        left = crate::cmd::intertwine::groups_of(d, &targets);
    }
    let mut count = json!({ "source": source.0, "count": targets.len() });
    if xfs.is_empty() && !restack {
        return Ok(count);
    }
    let q = with_art_strokes(p, json!({ "strokes": strokes, "corners": corners, "patterns": patterns }));
    let ids: Vec<NodeId> = xfs.iter().map(|(id, _)| *id).collect();
    let mut sc = scaling(s, &q);
    sc.patterns = transform_patterns(s, &q, &ids)?;
    let measure = s.bounds_measure();
    let doc = &s.doc()?.doc;
    let before = (crate::cmd::intertwine::Placed::needs_before(&placed, &left) || !checked.is_empty()).then(|| Arc::clone(doc));
    let apply = |d: &mut Document, _: &mut Selection, record: &mut dyn FnMut(NodeId, Affine, Scaling)| {
        let on_area_before = on_drawing_area(d, &ids);
        for id in unchanged {
            record(id, Affine::IDENTITY, sc);
        }
        let placements = d.corner_placements(ids.iter().copied());
        let mut masks = TransformedMasks::default();
        for &(id, xf) in &xfs {
            let mut applied = xf;
            if let Some(n) = d.node_mut(id) {
                if let Some(placement) = placements.get(&id) {
                    n.start_corner_axes(*placement, Some((xf, sc.repeater_extent)));
                }
                n.transform_with(xf, sc.for_edit(), &mut masks);
            }
            // A live effect that moves the art in page space (a Transform effect's offset) does
            // not turn with it: the measured reference point is put back where it was.
            if let Some(at) = pinned.get(&id)
                && let Some(b) = effects::preview::oriented_bounds_with(d, &[id], measure)
            {
                let now = b.to_doc() * craft_geom::reference_point(b.rect, reference as usize);
                let off = *at - now;
                if off.hypot() > 1e-9
                    && let Some(n) = d.node_mut(id)
                {
                    let shift = Affine::translate(off);
                    n.transform_with(shift, sc.for_edit(), &mut masks);
                    applied = shift * applied;
                }
            }
            // Pixel-aligned art snaps once, from its final place, as the rest of the object does not.
            if let Some(n) = d.node_mut(id) {
                keep_pixel_aligned_with(n, sc.for_edit(), &mut masks);
            }
            record(id, applied, sc);
        }
        if restack {
            d.keep_template_sources(&targets, |d| -> Result<()> {
                let moved = d.remove_many(&targets)?;
                d.insert_beside(vec![(source, moved.into_iter().map(Arc::unwrap_or_clone).collect())], false)?;
                // Targets moved out of an Intertwine group leave it as ordinary art.
                crate::cmd::intertwine::settle_members(d, &placed, &left)?.fit(before.as_deref(), d)
            })?;
        }
        ensure_stayed_on_drawing_area(d, &on_area_before)?;
        if let Some(before) = before.as_deref().filter(|_| !checked.is_empty()) {
            // Measured on a snapped copy: the edit itself snaps once, after Global Edit.
            let mut snapped = d.clone();
            crate::cmd::refresh_pixel_aligned(before, &mut snapped);
            for (id, _) in &xfs {
                let Some(at) = checked.get(id) else { continue };
                let ob = if by_strokes.contains(id) {
                    stroke_box(&snapped, *id, measure)
                } else {
                    effects::preview::oriented_bounds_with(&snapped, &[*id], measure)
                };
                let kept = ob.is_some_and(|b| (*at - b.to_doc() * craft_geom::reference_point(b.rect, reference as usize)).hypot() <= 1e-6);
                let misses = !kept
                    || ob.is_none_or(|b| match size {
                        "none" => false,
                        "width" => (b.rect.width() - w).abs() > 1e-6,
                        "height" => (b.rect.height() - h).abs() > 1e-6,
                        _ => (b.rect.width() - w).abs() > 1e-6 || (b.rect.height() - h).abs() > 1e-6,
                    });
                if misses {
                    return Err(bad(C, format!("object {} can't keep its size and reference point as it turns", id.0)));
                }
            }
        }
        Ok(())
    };
    let ((), wrap_dropped) = with_dropped(|| s.edit_with_mesh_transforms("Match Objects", apply))?;
    warn_dropped(&mut count, wrap_dropped);
    Ok(count)
}

/// The size a target of Match Objects ends with: for `size` "width" ("height") the source's width
/// `w` (height `h`), the other side following in proportion to the target's box `b`; for "both", the
/// source's width and height.
fn match_goal(size: &str, (w, h): (f64, f64), b: Rect) -> [f64; 2] {
    let follow = |side: f64, from: f64, to: f64| if from > 0.0 { side * to / from } else { side };
    match size {
        "width" => [w, follow(b.height(), b.width(), w)],
        "height" => [follow(b.width(), b.height(), h), h],
        _ => [w, h],
    }
}

/// What [`fit_turned`] fits a target of Match Objects to.
#[derive(Clone, Copy)]
struct Fit {
    /// The target's reference point, which stays in place.
    at: Point,
    /// That point's index on the 9-point grid.
    refi: usize,
    /// The width and height wanted ([`match_goal`]).
    goal: [f64; 2],
    /// Scale Strokes & Effects.
    strokes: bool,
    /// Scale Corners.
    corners: bool,
    /// The `symbolArtStrokes` value of the command's params, else the preference.
    art_strokes: Option<bool>,
    /// Whether brushed strokes are measured by their width, without the brush art.
    by_strokes: bool,
}

/// `xf`, which sizes and turns object `id`, made to give the object the size `fit.goal` (within
/// 1e-9 of the larger of 1 and each side, or what the coordinates measured can tell apart) as
/// `object.setBounds` measures it in the frame the object ends in. When it misses, for example when a
/// stroke or an effect does not turn with the art, scales in that frame are fitted with
/// [`refit_drawn`] from the object turned by `turned` alone, and point `fit.refi` of the fitted box
/// goes to `fit.at`. The object is measured before Align to Pixel Grid snaps it, as every transform
/// snaps it after. `None` when no scale gives the size or there is too much brush art to measure, and
/// an error of command `cmd` when the size can only be estimated.
fn fit_turned(s: &mut Session, id: NodeId, (xf, turned): (Affine, Affine), fit: Fit, cmd: &str) -> Result<Option<Affine>> {
    let Fit { at, refi, goal, strokes, corners, art_strokes, by_strokes } = fit;
    let mut q = json!({ "strokes": strokes, "corners": corners });
    if let Some(on) = art_strokes {
        q["symbolArtStrokes"] = json!(on);
    }
    let sc = scaling(s, &q);
    let how = s.bounds_measure();
    let d = &s.doc()?.doc;
    let Some(n) = d.node(id) else { return Ok(None) };
    let placement = d.corner_placement(id);
    let moved = |xf: Affine| {
        let mut n = n.clone();
        n.start_corner_axes(placement, Some((xf, sc.repeater_extent)));
        n.transform(xf, sc.for_edit());
        n
    };
    // The angle the object's box ends at after `xf`, as `Node::transform` sets it (a layer keeps its own).
    let angle_after = |xf: Affine| if n.is_layer() { n.bbox_angle } else { vectorcraft_doc::orient::transformed_angle(n.bbox_angle, xf) };
    // The frame the turn gives; sizing can leave the art without a width or a height to show it.
    let frame = OrientedBox { angle: angle_after(turned), rect: Rect::ZERO };
    let to_local = frame.to_doc().inverse();
    // Each has the whole work allowance, as the measurement of the object before the match has.
    let boxes = || d.symbol_boxes().with_exact_geometry();
    let brushes = BrushBoxes::default();
    // Set by a measurement that reached the work limit: no size is taken from it or after it.
    let limited = Cell::new(false);
    let measure_with = |symbols: &SymbolBoxes, xf: Affine| {
        if limited.get() {
            return None;
        }
        let b = if by_strokes {
            effects::preview::bounds_in_with(symbols, &moved(xf), to_local, how)
        } else {
            let b = effects::preview::shown_bounds_in_with(symbols, brushes.renew(), &moved(xf), to_local, how);
            b.filter(|_| !brushes.spent())
        };
        limited.set(symbols.bounds_work_limit_hit());
        b.filter(|_| !limited.get())
    };
    let measure = |xf: Affine| measure_with(&boxes(), xf);
    // The farthest coordinate measured along each side: an effect can draw the art so far out that the
    // sides of its box come out coarser than the size is wanted. In a frame at a slant, both sides
    // come from both coordinates.
    let farthest = Cell::new([0.0_f64; 2]);
    let upright = frame.angle.rem_euclid(90.0) == 0.0;
    let reach = |b: Rect| {
        let [x, y] = farthest.get();
        let (x, y) = (x.max(b.x0.abs()).max(b.x1.abs()), y.max(b.y0.abs()).max(b.y1.abs()));
        farthest.set(if upright { [x, y] } else { [x.max(y); 2] });
    };
    let tolerances = || {
        let [x, y] = farthest.get();
        [(goal[0], x), (goal[1], y)].map(|(side, far)| (1e-9 * side.max(1.0)).max(4.0 * f64::EPSILON * far))
    };
    let fits = |r: Rect| {
        let t = tolerances();
        (r.width() - goal[0]).abs() <= t[0] && (r.height() - goal[1]).abs() <= t[1]
    };
    let keeps_angle = |xf: Affine| craft_geom::normalize_deg(angle_after(xf) - frame.angle).abs() <= 1e-6;
    let rp = frame.to_local(at);
    // The object turned by `turned`, then scaled by `sx` and `sy` in the frame about the reference point.
    let scaled = |sx: f64, sy: f64| {
        frame.conjugate(Affine::translate(rp.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-rp.to_vec2())) * turned
    };
    // `xf` with point `refi` of the box as measured moved to the reference point's place: a stroke
    // or an effect that does not turn with the art moves it.
    let placed = |xf: Affine| -> Option<(Affine, Rect)> {
        let b = measure(xf)?;
        reach(b);
        let correction = rp - craft_geom::reference_point(b, refi);
        if correction.x.abs() <= 1e-12 && correction.y.abs() <= 1e-12 {
            return Some((xf, b));
        }
        let xf = frame.conjugate(Affine::translate(correction)) * xf;
        Some((xf, measure(xf)?))
    };
    let accepts = |xf: Affine, b: Rect| fits(b) && keeps_angle(xf);
    let sized = |xf: Affine| placed(xf).filter(|(xf, b)| accepts(*xf, *b)).map(|(xf, _)| xf);
    // The sizing above can leave the art without a width or a height that the turned object needs,
    // so the fit starts again from the object as it is, turned.
    let refit = || {
        let now = measure(turned)?;
        let ratio = |g: f64, v: f64| if v > 1e-9 { g / v } else { 1.0 };
        let start = (ratio(goal[0], now.width()), ratio(goal[1], now.height()));
        // The scales tried share one allowance, as those that `object.setBounds` tries do.
        let trials = boxes();
        let (sx, sy, _) = refit_drawn(|sx, sy| measure_with(&trials, scaled(sx, sy)), refi, goal, start, [true, true], Some(tolerances()))?;
        sized(scaled(sx, sy))
    };
    let fitted = sized(xf).or_else(refit);
    if limited.get() { Err(bounds_work_limit(cmd)) } else { Ok(fitted) }
}

/// The box of object `id` with its brushed strokes measured by their width, when Use Preview Bounds
/// takes their brush art into its box. `None` for any other object.
fn stroke_box(d: &Document, id: NodeId, how: effects::preview::Measure) -> Option<OrientedBox> {
    let symbols = d.symbol_boxes().with_exact_geometry();
    let n = d.node(id).filter(|n| how.preview && effects::preview::shows_brush_art(&symbols, n))?;
    let frame = OrientedBox { angle: n.bbox_angle, rect: Rect::ZERO };
    let rect = effects::preview::bounds_in_with(&symbols, n, frame.to_doc().inverse(), how)?;
    (!symbols.bounds_work_limit_hit()).then_some(OrientedBox { rect, ..frame })
}

/// Object `id` without its hidden members, which don't count where its art is. A group whose members are
/// all hidden has no box then and is grouped with nothing.
fn shown_art(d: &Document, id: NodeId) -> Option<Cow<'_, Node>> {
    let n = d.node(id)?;
    Some(vectorcraft_doc::without_hidden_members(n, false).map_or(Cow::Borrowed(n), Cow::Owned))
}

/// Refuses `ids` when one of them is the source image that a live tracing keeps as its first
/// member: in a group of its own it would leave that place, and the tracing would end.
fn refuse_trace_source(d: &Document, ids: &[NodeId], c: &str) -> Result<()> {
    match ids.iter().find(|id| crate::cmd::is_trace_source(d, **id)) {
        Some(id) => Err(bad(c, format!("object {} is the source image of an Image Trace object, which it can't leave", id.0))),
        None => Ok(()),
    }
}

fn group_overlapping(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.groupOverlapping";
    let roots = selected_roots(s)?;
    if roots.len() > MAX_OBJECTS {
        return Err(bad(C, "too many objects selected (at most 20000)"));
    }
    let d = &s.doc()?.doc;
    refuse_trace_source(d, &roots, C)?;
    let (symbols, brushes) = (d.symbol_boxes(), BrushBoxes::default());
    let preview = effects::preview::Measure { preview: true, glyphs: false };
    let items: Vec<(NodeId, (Option<NodeId>, Rect))> = roots
        .iter()
        .filter_map(|id| {
            let art = shown_art(d, *id)?;
            let b = effects::preview::shown_bounds_in_with(&symbols.unmeasured(), brushes.renew(), &art, Affine::IDENTITY, preview)?;
            Some((*id, (d.parent_of(*id), b)))
        })
        .collect();
    let keyed: Vec<(Option<NodeId>, Rect)> = items.iter().map(|(_, k)| *k).collect();
    let sets: Vec<Vec<NodeId>> = overlapping(&keyed).into_iter().map(|set| set.iter().filter_map(|i| Some(items.get(*i)?.0)).collect()).collect();
    group_each(s, "Group Overlapping Objects", &roots, sets)
}

fn group_rows(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.groupRows";
    if !p.is_object() {
        return Err(bad(C, "parameters must be an object"));
    }
    if p.get("direction").is_some_and(Value::is_null) {
        return Err(bad(C, "`direction` must be row or column"));
    }
    let rows = choice(p, C, "direction", &["row", "column"])?.unwrap_or("row") == "row";
    let roots = selected_roots(s)?;
    if roots.len() > MAX_OBJECTS {
        return Err(bad(C, "too many objects selected (at most 20000)"));
    }
    let d = &s.doc()?.doc;
    refuse_trace_source(d, &roots, C)?;
    let editable_roots: Vec<_> = {
        let editable = d.editable();
        roots.iter().copied().filter(|id| editable(*id) && d.node(*id).is_some_and(|n| !n.is_layer())).collect()
    };
    for id in &editable_roots {
        let parent = d.parent_of(*id);
        let valid_parent = parent.and_then(|parent| d.node(parent)).is_some_and(|n| {
            matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
                && !n.is_compound_shape()
                && n.extras().shaper.is_none()
                && n.extras().objects_on_path.is_none()
                && !vectorcraft_tools::builder::is_live_paint(n)
        });
        let in_graph = parent
            .and_then(|parent| d.ancestry(parent))
            .is_some_and(|ancestors| ancestors.iter().any(|ancestor| d.node(*ancestor).is_some_and(|n| n.extras().graph.is_some())));
        if !valid_parent || in_graph {
            return Err(bad(C, "selected objects must be in a layer or group without live structural roles"));
        }
    }
    // Each object's row key (its parent and its artboard) and its extent across the rows.
    type Keyed = ((NodeId, usize), (f64, f64));
    let symbols = d.symbol_boxes();
    let brushes = BrushBoxes::default();
    let mut clips = vectorcraft_doc::ClippingPathCache::default();
    let items: Vec<(NodeId, Keyed)> = editable_roots
        .iter()
        .filter_map(|id| {
            let parent = d.parent_of(*id)?;
            if clips.get(d, parent) == Some(*id) {
                return None;
            }
            let art = shown_art(d, *id)?;
            let b = effects::preview::shown_visual_bounds(&symbols.unmeasured(), brushes.renew(), &art)?;
            let extent = if rows { (b.y0, b.y1) } else { (b.x0, b.x1) };
            Some((*id, ((parent, d.artboard_for_bounds(b)?), extent)))
        })
        .collect();
    let keyed: Vec<_> = items.iter().map(|(_, k)| *k).collect();
    let sets: Vec<Vec<NodeId>> = rows_of(&keyed).into_iter().map(|set| set.iter().filter_map(|i| Some(items.get(*i)?.0)).collect()).collect();
    let mut selection = roots;
    selection.extend(s.doc()?.selection.objects.iter().copied().filter(|id| d.node(*id).is_some_and(|n| n.is_layer())));
    group_each(s, if rows { "Group by Row" } else { "Group by Column" }, &selection, sets)
}

/// Put each of `sets` (two or more of the selected top-level objects `roots`, each in stacking order) into a
/// new group of its own at its frontmost member's place, as undo step `label`, and select the new groups and
/// the objects of `roots` left alone. No step when `sets` is empty.
fn group_each(s: &mut Session, label: &str, roots: &[NodeId], sets: Vec<Vec<NodeId>>) -> Result<Value> {
    if sets.is_empty() {
        return Ok(json!({ "groups": [], "grouped": 0 }));
    }
    let grouped: std::collections::HashSet<NodeId> = sets.iter().flatten().copied().collect();
    let groups = s.edit(label, |d, sel| {
        // Every group at once: the members behind each front one go, then each front one is
        // replaced by its group (one pass over the tree each, however many groups).
        let (mut places, mut behind, mut groups) = (vec![], vec![], vec![]);
        for set in &sets {
            let Some((&front, rest)) = set.split_last() else { continue };
            let children: Vec<Arc<Node>> = set.iter().filter_map(|id| d.node(*id).cloned().map(Arc::new)).collect();
            let gid = d.alloc_id();
            places.push((front, vec![Node::group(gid, children)]));
            behind.extend_from_slice(rest);
            groups.push(gid);
        }
        d.keep_template_sources(&sets.concat(), |d| {
            d.remove_many(&behind)?;
            d.insert_beside(places, true)
        })?;
        sel.set(groups.iter().copied().chain(roots.iter().copied().filter(|id| !grouped.contains(id))));
        Ok(groups)
    })?;
    Ok(json!({ "groups": groups.iter().map(|i| i.0).collect::<Vec<_>>(), "grouped": grouped.len() }))
}

fn randomize_opacity(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.randomizeOpacity";
    let min = number_in(p, "min", 30.0, (0.0, 100.0), C)?;
    let max = number_in(p, "max", 100.0, (0.0, 100.0), C)?;
    if min > max {
        return Err(bad(C, "`min` is greater than `max`"));
    }
    let mut rng = Rng::new(whole_or(p, "seed", 0, C)?);
    let ids = checked_ids_or_selection(s, p, C)?;
    if ids.is_empty() {
        return Ok(json!({ "count": 0 }));
    }
    let (lo, hi) = ((min / 100.0) as f32, (max / 100.0) as f32);
    // A run that gives every object the opacity it has records no undo step.
    edit_if_changed(s, "Randomize Opacity", |_, d| {
        let mut changed = vec![];
        for id in &ids {
            let o = rng.range(lo, hi);
            if let Some(n) = d.node_mut(*id)
                && n.opacity != o
            {
                n.opacity = o;
                changed.push(*id);
            }
        }
        keep_series_opacity(d, &changed);
        Ok(((), !changed.is_empty()))
    })?;
    Ok(json!({ "count": ids.len() }))
}

/// Store on their graphs the opacity just given to the paths among `changed` (objects whose opacity changed) that are
/// directly in a graph series, with their blend mode, so that every path of the series has them when the graph is drawn
/// again; the frontmost of them in a series sets them. A series group among `changed` has its own opacity stored for the
/// group.
fn keep_series_opacity(d: &mut vectorcraft_doc::Document, changed: &[NodeId]) {
    let mut marks = series_children_in_paint_order(d, changed);
    marks.extend(series_groups_among(d, changed));
    capture_series_object_opacity(d, &marks);
}

fn sort(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.arrange.sort";
    check_switches(p, &["symbolArtStrokes", "patterns"], C)?;
    let by = choice(p, C, "by", &SORT_KEYS)?.unwrap_or("area");
    let apply = choice(p, C, "apply", &SORT_KEYS)?.unwrap_or("stacking");
    let order = choice(p, C, "order", &["ascending", "descending", "random"])?.unwrap_or("ascending");
    let distribute = switch_or(p, "distribute", false, C)?;
    let mut rng = Rng::new(whole_or(p, "seed", 0, C)?);
    let strokes = scale_strokes(s, p, C)?;
    let corners = scale_corners(s, p, C)?;
    let ids = checked_ids_or_selection(s, p, C)?;
    if ids.len() > MAX_OBJECTS {
        return Err(bad(C, "too many objects selected (at most 20000)"));
    }
    let d = &s.doc()?.doc;
    // The objects in stacking order, from the back (their index paths, found in one walk).
    let paths = d.index_paths(ids.iter().copied());
    let mut placed: Vec<(&Vec<usize>, NodeId)> = ids.iter().filter_map(|id| Some((paths.get(id)?, *id))).collect();
    placed.sort_by(|a, b| a.0.cmp(b.0));
    let items: Vec<Sorted> = placed
        .into_iter()
        .filter_map(|(path, id)| {
            let (&slot, up) = path.split_last()?;
            let parent = if up.is_empty() { None } else { Some(d.node_at(up)?.id) };
            Some(Sorted { id, parent, slot, b: s.transform_box(&[id])?, opacity: f64::from(d.node(id)?.opacity) * 100.0 })
        })
        .collect();
    let keys: Vec<f64> = items.iter().enumerate().map(|(i, o)| attribute(by, o, i)).collect();
    // The objects in sorted order; equal keys keep their stacking order.
    let mut rank: Vec<usize> = (0..items.len()).collect();
    match order {
        "random" => rng.shuffle(&mut rank),
        "descending" => rank.sort_by(|a, b| keys[*b].total_cmp(&keys[*a])),
        _ => rank.sort_by(|a, b| keys[*a].total_cmp(&keys[*b])),
    }
    let count = json!({ "count": items.len() });
    if apply == "stacking" {
        // Each layer or group's objects take its objects' places, from the back, in sorted order.
        let mut groups: HashMap<Option<NodeId>, Vec<usize>> = HashMap::new();
        for o in rank.iter().filter_map(|i| items.get(*i)) {
            groups.entry(o.parent).or_default().push(o.slot);
        }
        if groups.values().all(|slots| slots.is_sorted()) {
            return Ok(count);
        }
        s.edit("Sort Objects", |d, _| {
            for (parent, from) in groups {
                let ch = d.children_mut(parent)?;
                let nodes: Vec<Arc<Node>> = from.iter().filter_map(|i| ch.get(*i).cloned()).collect();
                let mut to = from;
                to.sort_unstable();
                for (slot, n) in to.into_iter().zip(nodes) {
                    if let Some(c) = ch.get_mut(slot) {
                        *c = n;
                    }
                }
            }
            Ok(())
        })?;
        return Ok(count);
    }
    // The values the objects get, smallest first: theirs, or evenly from the smallest to the largest.
    let mut values: Vec<f64> = items.iter().enumerate().map(|(i, o)| attribute(apply, o, i)).collect();
    values.sort_by(f64::total_cmp);
    if let (true, Some(&lo), Some(&hi)) = (distribute && values.len() > 1, values.first(), values.last()) {
        let steps = (values.len() - 1) as f64;
        values = (0..values.len()).map(|j| lo + (hi - lo) * j as f64 / steps).collect();
    }
    let wanted: Vec<(&Sorted, f64)> = rank.iter().filter_map(|i| items.get(*i)).zip(values).collect();
    if apply == "opacity" {
        // The opacity each object is given, as stored; an object whose stored opacity it already is has not changed.
        let given: Vec<(NodeId, f32)> = wanted.iter().map(|(o, v)| (o.id, (v / 100.0) as f32)).collect();
        let changed: Vec<NodeId> = given.iter().filter(|(id, a)| d.node(*id).is_some_and(|n| n.opacity != *a)).map(|(id, _)| *id).collect();
        if changed.is_empty() {
            return Ok(count);
        }
        s.edit("Sort Objects", |d, _| {
            for (id, a) in &given {
                if let Some(n) = d.node_mut(*id) {
                    n.opacity = *a;
                }
            }
            keep_series_opacity(d, &changed);
            Ok(())
        })?;
        return Ok(count);
    }
    let mut xfs = Vec::with_capacity(wanted.len());
    for (o, v) in wanted {
        let q = match apply {
            "x" => json!({ "x": v, "reference": 0 }),
            "y" => json!({ "y": v, "reference": 0 }),
            "width" => json!({ "width": v, "strokes": strokes, "corners": corners }),
            "height" => json!({ "height": v, "strokes": strokes, "corners": corners }),
            // An area: both sides in proportion; an object without one keeps its size.
            _ => {
                let (w, h) = (o.b.rect.width(), o.b.rect.height());
                let k = if w * h > 1e-12 { (v / (w * h)).sqrt() } else { 1.0 };
                json!({ "width": w * k, "height": h * k, "strokes": strokes, "corners": corners })
            }
        };
        xfs.push((o.id, object_bounds_transform(s, &with_art_strokes(p, q), o.id)?));
    }
    transform_each(s, "Sort Objects", p, strokes, corners, &xfs)?;
    Ok(count)
}
