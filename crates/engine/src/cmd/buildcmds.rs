//! Shape Builder (`shapeBuilder.*`), Live Paint (`livePaint.*`) and Image Trace (`imageTrace.*`).
//!
//! **Live Paint groups** need no special node kind: a Live Paint group is a plain group that
//! stores Gap Options, or whose name starts with "Live Paint", and that holds a group named "Live
//! Paint Sources". That group is its first child, hidden, and holds the original paths (the planar
//! map's inputs, used by Release, Merge and re-computation); then come the faces (paths named
//! "Face", fill only) and the edges (open paths named "Edge", stroke only). See
//! `vectorcraft_tools::builder` for the shared helpers.
//!
//! **Image Trace** makes a group named "Image Trace" holding the source image (hidden, bottom)
//! and the traced filled paths above it, mapped with the image's transform. Expand drops the
//! image (a plain group of paths remains); Release puts the image back in place of the group.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Point, Rect, SubPath};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer, LineCap, LineJoin, StrokeLayer};
use vectorcraft_doc::{Appearance, Document, GapOptions, GapSize, LiveShape, Node, NodeId, NodeKind, Selection, TraceView};
use vectorcraft_tools::builder::{
    self as b, BuilderMap, EDGE_NAME, FACE_NAME, LIVE_PAINT_NAME, SOURCES_NAME, Touched, edge_near, face_at, is_live_paint, sorted_roots,
};
use vectorcraft_trace as tr;

use super::draw2::replace_with_pieces;
use super::edit::{editable_roots, outermost, roots_in_paint_order, selected_roots};
use super::paint::paint_from;
use super::pathops::{Beside, as_one_key, is_blend_key, shape_node};
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, check_numbers, cmd, color_value, f64_or, finite_numbers, has_doc, named_ids, number_or,
    object_param, point_param, switch_or,
};

mod live_paint;
mod shape_builder;
mod trace;

pub use live_paint::live_paint_gaps;
pub(crate) use live_paint::{
    LivePaintMove, check_part_name, clear_part_name, is_face_or_edge, isolated_live_paints, keep_live_paint, merge_drawn_in_isolation,
};
use live_paint::{lp_expand, lp_fill, lp_gap_options, lp_info, lp_make, lp_merge, lp_release, lp_stroke_edge};
use shape_builder::{sb_copy_region, sb_merge, sb_regions};
pub use trace::{
    REMOVED_TRACE_SETTING, TRACE_PRESET_EXTS, TRACE_PRESET_FORMAT, TRACE_PRESET_MAX_BYTES, TracePreset, TracePresetChange, TraceRun, Traced,
    image_trace_target,
};
pub(crate) use trace::{TracePresetChanges, is_seam_fills, is_trace_group, is_trace_source};
use trace::{
    trace_expand, trace_make, trace_presets_delete, trace_presets_export, trace_presets_import, trace_presets_save, trace_release, trace_set_view,
};

/// Name of an Image Trace group.
pub use vectorcraft_doc::TRACE_NAME;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "shapeBuilder.merge",
            "Shape Builder",
            [],
            None,
            "{ids?|id?: [id…] (default: selection; a path of a compound path stands for the compound path, and is left out if any of its paths is hidden, locked, or on a locked artboard), points: [[x,y]…] (drag path; one point = click; may be left out with rect), rect?: [x, y, width, height] (Shift-drag marquee from where the drag started, x and y, to x+width and y+height; width and height may be negative: touches every region whose outline crosses the rectangle or has an anchor inside it and the region holding the whole rectangle, the region under x, y comes first and the one under the opposite corner comes next; with points, it also touches the regions along them; for pickColorFrom, x, y is the drag's first point and the opposite corner is its last), erase?: bool (erase mode, Alt: deletes the regions touched, and the pieces of open paths that cut regions and the edges (outline pieces between the points where paths meet; see shapeBuilder.regions) within tolerance, except that a point in a region no more than twice the tolerance across there touches the region; a deleted edge opens its path there, and edges bounding a deleted region go with it; the edges of a clip group taken as one object cannot be erased on their own; what is left of each path keeps its look, with gradients fitted to its bounds kept where they were on it, its name, opacity mask and attributes, and its fill rule unless merged regions shaped it), splitStroke?: false (In Merge Mode, Clicking Stroke Splits the Path; not with erase or rect: when the one point of a click is within tolerance of a stroke, the path that stroke is on splits in two instead of a merge: the path keeps the rest of it, and a copy of the path holding the run of it from the anchor or crossing point before the click to the one after it, in the path's direction, goes directly above it (a key of a blend stays one object: a path of both, or a group of them when the run takes paint of its own); both keep the path's gradients where they were on it; the other objects stay as they are; with pickColorFrom \"swatches\" or fill, the run's stroke takes that paint; a path in a Live Paint group or a Shaper Group does not split, and nor does a path the run is all of, such as a lone line, or all but 0.05 pt or less of (a ten-thousandth of the larger side of a path over 500 pt)), tolerance?: pt 0..1000 (2, erase or splitStroke), gap?: pt (0–72; 0: Gap Detection off; when the gap search passes its work limit, the command is an error and changes nothing), openFilledAsClosed?: true (Consider Open Filled Paths as Closed: an open subpath is closed by an invisible straight edge if that subpath by itself encloses a measurable area, any fill row is shown, painted and above 0% opacity, and Don't Fill Open Paths does not hide the fill. The area check ignores the object's fill rule. A tiny area for the subpath's size, or a subpath too complex to measure, does not count. If the option is off or any condition fails, the subpath stays open and cuts the regions it crosses), pickColorFrom?: \"artwork\" (default: the merged shape takes the look of the front-most object under the first point, else under the last point, else of the front-most object) | \"swatches\" (the current fill, with the rest of the look of the front-most object over the first region the drag touches that an object covers, else of the front-most object), fill?: \"#rrggbb\" | {color|swatch|gradient|pattern|none} (overrides pickColorFrom)} replaces the paths it uses where they are; the merged shape goes in place of its style source unless a surrounding mask would hide part of it, in which case it uses the front-most contributor whose masks show it all, and keeps the opacity and blending mode that the groups around the style source gave it, with its own opacity at most 100%: in a group of a lower opacity than that it shows at the group's. If no place shows the whole merge, the command returns an error and changes nothing. Other selected objects (type, hidden or locked objects, clipping paths) stay, and a group goes only when it is left empty. A clip group with filled art, an image or type in it is one object with the outline of its clipping path. Its remainder is the group with a smaller clipping path. A merge inside it that takes its paint copies the group with the merged shape as its clipping path. With fill or pickColorFrom \"swatches\", it makes a path with that paint. A merge that goes past it makes a path with the look of its front-most filled path there (a clip group with a locked object in it stays as it is; the paths of any other clip group or clipped layer are cut to what its clipping path shows) → {ids (selected after: each selected object still there, or what took its place), merged, regions, lines, edges (counts deleted, merged or split), split?: id (the run split off, after a split), warning?: text (when what is left of a path that overlaps itself more than 256 times lost lines inside it, or lost text wrap options because wrapping text around it would take too much work), warningDetails?: with lost options, the same warnings as separate strings}; after a split, ids are the roots, with the rest and the run in place of the path when it was one",
            has_selection_or_ids,
            sb_merge
        ),
        cmd!(
            query "shapeBuilder.regions",
            "Shape Builder Regions",
            [],
            None,
            "{ids?|id? (as shapeBuilder.merge, including which named paths of a compound path are left out), gap?: pt (0–72; 0: Gap Detection off; a positive value uses the bridge rule in livePaint.gapOptions and can keep pockets between touching contours separately selectable after a merge; when the gap search passes its work limit, the query is an error), openFilledAsClosed?: true (as shapeBuilder.merge)} → {regions: [{bounds: [x0,y0,x1,y1], area: pt² or null when it cannot be measured, sources: [id…]}], lines: [{bounds, source: id}], edges: [{bounds, source: id}]} faces of the planar arrangement (unfilled open paths cut them, and filled ones too with openFilledAsClosed false or while Don't Fill Open Paths hides their fills; sources is empty for an area only they enclose; a path that crosses itself is cut along its own outline, up to 65,536 segments in all; clipped art counts as in shapeBuilder.merge), the pieces of those open paths and the edges (the other paths' outlines cut where paths meet, excluding clip group inputs; source: the front-most path along it), which erasing deletes",
            has_selection_or_ids,
            sb_regions
        ),
        cmd!(
            "shapeBuilder.copyRegion",
            "Fill Area",
            [],
            None,
            "{point: [x,y], ids?|id?: [id…] (the objects or layers whose paths bound areas, a path of a compound path standing for the compound path; default: every layer, nothing needs to be selected), gap?: pt (0–72; 0: Gap Detection off; out of range is an error, and so is a gap search that passes its work limit, which changes nothing), openFilledAsClosed?: true (as shapeBuilder.merge), fill?, stroke?: \"#rrggbb\" | {color|swatch|gradient|pattern|none} (default: the current fill and stroke, with the current stroke weight), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} add a new closed path of the area under point that the visible, unlocked paths enclose (the region of shapeBuilder.regions holding it: areas a shape already fills and areas open paths bound count too; a path a clipping mask clips bounds areas only where every mask around it shows it; a compound path or group used as a mask does not bound areas with the parts of its outline on the mask's edge with no shown area beside them, unless a stroke on the mask draws), directly above the front-most object along the area (its outline touches the area's outline, or it covers the area; when a group, Live Paint group, Shaper group or clipping group holds that path, above the outermost group in its layer, never inside it), and select it; in isolation mode only the paths of the isolated layer or group bound areas (with ids, the paths of the listed objects that are in it, and all of its paths when a listed layer or group holds it or is it; other listed objects are ignored), and the new path goes inside it, directly above the object in it that holds that path; no area is found while the isolated object is not a layer or group (a path or compound path), is a Live Paint group, compound shape, Shaper group, graph, Image Trace result, dimension, flare or Objects on Path group, is a layer or group with a live effect or a clipping mask, or lies inside one of these or inside an envelope; the paths around the area are not changed; a point in no enclosed area is an error and changes nothing (no undo step); when the paths together have more than 65,536 segments, only an area the paths near the point enclose is found → {id, above (the object the new path went above), warning?: a stroke outline was too complex to trim}",
            has_doc,
            sb_copy_region
        ),
        cmd!(
            "livePaint.make",
            "Make",
            ["Object", "Live Paint"],
            Some("Cmd+Alt+X"),
            "{ids?|id?} build a Live Paint group from the selected paths (paths, compound paths and groups of them; type, images and other objects are refused, and so is an object in `ids` that is hidden, locked or on a locked artboard, nothing changes); a path in a clip group counts where the clipping path shows it, and an edge made by the clipping path takes the stroke of the front-most source behind it whose own outline shows there and has a stroke that draws, if any; a selected clipping path counts with its whole outline: the group made of it alone takes its place as the clipping path, and one made of it and other paths releases the clip; each covered face starts with the fill rows that draw (shown, with paint and an opacity above 0) of its front-most covering source that has one and an opacity above 0, and each edge with the stroke rows that draw (also a weight above 0) of its source, in order with their settings and with that source's opacity and blending mode (on a path cut into several edges, dashes go on along the path with the lengths set, without the fit of dashes aligned to corners and path ends, arrowheads stay at its own ends, and a width profile or brush stays only on an edge that runs the whole path); a face or edge given no such row has one unpainted row; with a Live Paint group among them, add the others to it as livePaint.merge does; a Live Paint group alone has nothing to add, so it is selected and nothing changes (no undo step). The command stops with an error and leaves the art unchanged when the paths are too many or too complex to map. This happens when the paths have more than 131,072 pieces once cut where they meet, or exceed the sweep's work budget, which counts pairs of segments with overlapping bounds. → {id, faces, edges, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_selection_or_ids,
            lp_make
        ),
        cmd!(
            "livePaint.merge",
            "Merge",
            ["Object", "Live Paint"],
            None,
            "{ids?|id?} add the other selected paths (compound paths, groups of paths and Live Paint groups too; type, images and other objects are refused, and so is an object in `ids` that is hidden, locked or on a locked artboard, nothing changes) to the bottom-most Live Paint group, keeping its id, its paint and its own properties (name, transparency, appearance, opacity mask, graphic style link); when that group is a clipping path, its clip group or clipping layer is released, so the added art shows; a Live Paint group alone has nothing to add, so it is selected and nothing changes (no undo step). The command stops with an error and leaves the art unchanged when the paths are too many or too complex to map. This happens when the paths have more than 131,072 pieces once cut where they meet, or exceed the sweep's work budget, which counts pairs of segments with overlapping bounds. → {id, faces, edges, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_multi_or_ids,
            lp_merge
        ),
        cmd!(
            "livePaint.release",
            "Release",
            ["Object", "Live Paint"],
            None,
            "{id?, ids?: [id…] (instead of id; a group that is hidden, locked or on a locked artboard is refused)} replace Live Paint groups with their original paths → {ids, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_selection_or_ids,
            lp_release
        ),
        cmd!(
            "livePaint.expand",
            "Expand",
            ["Object", "Live Paint"],
            None,
            "{id?, ids?: [id…] (instead of id; a group that is hidden, locked or on a locked artboard is refused)} turn Live Paint groups into plain groups of the faces and edges that draw, with all their fill and stroke rows: a shown face or edge with an opacity above 0 and a shown fill or stroke row that has paint and an opacity above 0 (a stroke also a weight above 0), whichever row is on top → {ids}",
            has_selection_or_ids,
            lp_expand
        ),
        cmd!(
            "livePaint.gapOptions",
            "Gap Options",
            [],
            None,
            "{id?, ids?: [id…] (instead of id; default: the selected Live Paint groups; a group that is hidden, locked or on a locked artboard is refused), detect?: bool (Gap Detection: paint stops at gaps up to size wide), size?: \"small\" (3 pt) | \"medium\" (6 pt) | \"large\" (12 pt) | pt (custom, over 0 up to 72) (Paint Stops At), color?: #rrggbb or a layer color's name such as \"Red\" (Gap Preview Color; a hex color with an alpha part, #rrggbbaa or #rgba, is an error), closeGaps?: bool (add an unpainted path across each gap up to size wide to the group's paths)} set the Gap Options of Live Paint groups (what is not given stays as it was; a group starts with detect false, small and Red) and make their faces again, keeping their paint; when every group already has the options and closeGaps finds no gap, nothing changes (no undo step). The command stops with an error and leaves the art unchanged when a group's paths are too many or too complex to map. This happens when the paths have more than 131,072 pieces once cut where they meet, or exceed the sweep's work budget, which counts pairs of segments with overlapping bounds. The paths include lines across the gaps when detect is on. When the gap search passes its work limit, closeGaps, and building the faces with detect on, stop the command with an error, and it changes nothing; closeGaps then adds no path. Other changes, such as detect: false or a new color, still apply, and gapsLimited is true. A gap that a path added by closeGaps already crosses is not found again. → {ids, faces, gaps: [[x0,y0,x1,y1]…] (the gaps up to size wide that no path closes, from a loose end of a path to where it closes to, or across a narrow approach between two closed paths. If those paths touch elsewhere, a bridge requires the channel to widen beyond the gap size in both directions before it reaches a contour contact or a short connection along an open path between the channel sides. Gap Detection closes the returned gaps for paint; with gapsLimited, as livePaint.info lists them), gapsLimited (the gap search passed its work limit, so gaps may be missing), closed (paths added), warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_selection_or_ids,
            lp_gap_options
        ),
        cmd!(
            "livePaint.fill",
            "Live Paint Bucket",
            [],
            None,
            "{group?: id | ids?|id?: [id…] (paths to make live first, as livePaint.make does; a group or path that is hidden, locked or on a locked artboard is refused), point: [x,y], points?: [[x,y]…] (a drag polyline starting at point; 1 to 4096 finite canvas points; fills every crossed face of the same group), continuation?: [[[x,y]…]…] (further path chunks of 1 to 4096 finite canvas points each; each starts at the preceding chunk's last point; requires points), scope?: \"one\" (default: the face alone) | \"connected\" (a double-click: also each face reached across edges that are hidden or draw no stroke, as a flood from the face; a stroked edge, a hidden face or a Gap Detection gap stops it) | \"samePaint\" (a triple-click: also every face of the group whose fill is match; \"connected\" and \"samePaint\" are refused with points), match?: paint (as the document stores it, the `fill` of a face's appearance; where a gradient or pattern lies is not compared; scope samePaint only; default: the face's fill), color?|swatch?|pattern?|gradient?|none? (as paint.setFill, each face placing a gradient on its own bounds; default: current fill; a color in #rrggbbaa or #rgba is refused), patternMatrix?: [a,b,c,d,e,f], tint?: 0..100, keepModel?: bool (all three as paint.setFill), outline?: bool (false; true: the view is in outline, where clipping masks hide nothing except on template layers, which the view still draws with their masks)} fill the face containing point, skipping hidden faces and what the clipping masks around the group hide at point and along the drag: each face reached has its fills replaced by one fill with the paint, shown, fully opaque and blending normally, in the place of its topmost fill (none leaves one fill of none, or no fill where the face had none), and its strokes and its own opacity stay as they are; when every face it reaches already has only that one fill, nothing changes (no undo step, and the recent colors stay as they are), unless the call makes the group first → {group, face, count (faces reached), warning? (the new group lost text wrap options because wrapping text around it would take too much work)}",
            has_doc,
            lp_fill
        ),
        cmd!(
            "livePaint.strokeEdge",
            "Live Paint Bucket (Stroke)",
            [],
            None,
            "{group: id (one that is hidden, locked or on a locked artboard is refused), point: [x,y], color?|swatch?|pattern?|gradient?|none? (as paint.setStroke, each edge placing a gradient on its own bounds, grown by half the width; `gradient` with `dither` is refused and dithered gradient swatches are accepted; default: current stroke), width?: pt (0 to 1000; default: current weight), tolerance?: pt 0..1000 (4), points?: [[x,y]…] (a drag polyline starting at point; 1 to 4096 finite canvas points; also paints every edge of the group, hidden edges skipped, that the polyline crosses or comes within 0.0001 pt of), continuation?: [[[x,y]…]…] (further path chunks of 1 to 4096 finite canvas points each; each starts at the preceding chunk's last point; requires points), scope?: \"one\" (default: the edge alone) | \"connected\" (a double-click: also each edge joined to it, end to end, through edges that draw with stroke paint match) | \"samePaint\" (a triple-click: also every edge of the group that draws with stroke paint match; \"connected\" and \"samePaint\" are refused with points), match?: paint (as the document stores it; where a gradient or pattern lies is not compared; scope connected or samePaint only; default: the stroke paint the edge draws with; an edge draws with the paint of its topmost stroke that is shown, with paint, above 0 pt and not fully transparent, and with none when the edge is fully transparent or has no such stroke), through?: [id…] (scope connected only; at most 4096 of the group's edges, each given once, counted as drawing with stroke paint match whatever they draw with, such as another edge a double-click's clicks painted; a hidden edge among them is skipped, and any other id is an error), patternMatrix?: [a,b,c,d,e,f], tint?: 0..100, keepModel?: bool (all three as paint.setFill), outline?: bool (false; true: the view is in outline, where clipping masks hide nothing except on template layers, which the view still draws with their masks)} paint the edge nearest point, skipping hidden edges, the parts of edges that the clipping masks around the group hide, and the drag where they hide it: each edge reached has its strokes replaced by one stroke with the paint and width, shown, fully opaque and blending normally, in the place of its topmost stroke and with the dashes, caps and arrowheads of its topmost shown stroke, or of its topmost stroke when all are hidden (a new stroke above the fills when it has none; none leaves one stroke of none, or no stroke where the edge had none), and its fills stay as they are; when every edge it reaches already has only that one stroke (at any width for none), nothing changes (no undo step, and the recent colors stay as they are) → {group, edge, count (edges reached)}",
            has_doc,
            lp_stroke_edge
        ),
        cmd!(
            query "livePaint.info",
            "Live Paint Info",
            [],
            None,
            "{group?|id?: Live Paint group id (one required; id is read when group is left out)} → {faces: [{id, fill (top fill), bounds, appearance: [row…]}], edges: [{id, stroke (top stroke), width (top stroke's), appearance: [row…]}], where a row is {index (in the part's fill and stroke stack, bottom first), kind: \"fill\"|\"stroke\", paint, opacity: 0..1, visible, width?: pt (strokes only), drawn (the part is shown with opacity above 0, and the row is shown, has paint and opacity above 0, a stroke also width above 0)}, sources, gapOptions: {detect, size: \"small\"|\"medium\"|\"large\"|pt, points, color: #rrggbb} (as livePaint.gapOptions sets them), gaps: [[x0,y0,x1,y1]…] (as livePaint.gapOptions returns them; when the gap search passes its work limit, only the gaps of the part of the search that stays within its own limit: those from loose ends when the search between closed paths passes its limit, those between closed paths when the search from loose ends passes its limit, and none when both pass theirs), gapsLimited (the gap search passed its work limit, so gaps may be missing)}",
            has_doc,
            lp_info
        ),
        cmd!(
            "imageTrace.make",
            "Make",
            ["Object", "Image Trace"],
            None,
            "{id?: image or Image Trace group (default: selection; one that is hidden, locked or on a locked artboard is refused), preset?: name (imageTrace.presets), savedPreset?: {settings} (a saved preset's settings, which the journal records so a replay traces with them after the preset is changed, renamed or deleted; used in place of the saved preset `preset` names), enhanced?: false (the preset's enhanced version: with Auto Grouping, and with Shapes in all but High Fidelity Photo; Flat Logo has none and is traced as it is), params?: {mode: \"blackAndWhite\"|\"grayscale\"|\"color\"|\"logo\", threshold: 0-255, palette: \"limited\"|\"fullTone\"|\"automatic\"|\"documentLibrary\" (color mode; limited: the `colors` best colours, fullTone: as many as the tones need, more with colorDetail, split into at least colorDetail colors where the image has that many before colors that look alike merge (less than 5 apart in Oklab × 100 and thoroughly mixed, or less than 1.5 and mixed in patches), automatic: flat art with its own colours, else as many as the tones need without fullTone's least count, merging close RGB colors, documentLibrary: at most `colors` of the library's colours, as they are), colors: 2-256, colorDetail: 0-100 (fullTone, automatic), library: \"document\" (the document's swatches) or a swatch library id or name (swatch.library.list; documentLibrary), colorGroup?: name (color mode, documentLibrary with library \"document\": the colors of that document color group instead of every swatch; \"\" is every swatch), paths: 0-100, corners: 0-100, noise: px (an area smaller than this joins the color it shares the longest border with; when that color is far from its own and the area is 2 px or more, or a single pixel whose longest border is not tied between colors, it joins the neighboring color nearest its pixels among those sharing at least a tenth of that border), method: \"abutting\"|\"overlapping\" (abutting with fills, not mode logo: a \"Seam Fills\" clip group under the paths holds strokes along the edges two filled paths share, 1.5 image pixels wide (VectorCraft's own width), in the color of the lower path (on an image stretched more one way than another, each stroke's outline in image pixels as a filled path), clipped to the image's box within the traced paths' box; paths that became live shapes get none; the paths are not changed), ignoreWhite (leave out white areas), ignoreColor?: \"#rrggbb\" (with ignoreWhite: the colour left out instead of white), ignoreBackground: false (with ignoreWhite: only the areas of the ignored color that reach the image's edge are left out), keepColors?: [\"#rrggbb\"…] (not mode logo: only the palette colors within about 30 levels of a listed color are traced; empty: every color), snapCurvesToLines, shapes: false (filled outlines that are a circle, an ellipse, a rectangle or a regular polygon come out as that live shape), autoGrouping: false (each path that has others inside it is grouped with them; objects can't be nested more than 32 deep, so paths nested deeper join the group around them), gradients: false (grayscale and color: an area whose colour changes evenly along one direction is one path with a linear gradient fill), fills: true, strokes: false (Create: lines up to strokeWidth wide become stroked centre lines; without fills, wider areas become stroked outlines), strokeWidth: px (10), variableWidth: false (with strokes: a line whose width changes along it keeps its widths as a width profile instead of one middle width; such lines that meet become one path between each two ends or junctions), logoColors?: [\"#rrggbb\"…] (mode logo: flat-colour logos only; colours found automatically or named here, at most ten; white is its own color, and a named color with every channel 245 or more is taken as that white, except with logoColors named, logoWhite false and no ignoreWhite; noise = areas under noise/10 px ignored; edges to a fraction of a pixel, sharp corners restored, lines and circles snapped; enclosed transparent areas are painted white while white is its own color, and stay holes with ignoreWhite or without a white of its own; fills/strokes are ignored; gradients and photos are refused, judged by the image's own colors also when logoColors are named), logoWhite: true (mode logo with logoColors named; false traces the named colors only: white areas take the nearest of them, a named white is kept and enclosed transparent areas stay holes; with ignoreWhite, white areas are left out either way)}, view?: as imageTrace.setView (default: the traced object's own, else tracingResult; the Split view keeps the traced object's divider, else 0.5, and imageTrace.setView sets it), ids?: [id…] (instead of id)} → {id, paths, anchors, colors, warnings: [text…] (the image is over 1500 px on a side, so it traces more slowly; or it was traced scaled down; Flat Logo names only the size it traced a larger image at; or a keepColors color matches none the trace found, or nothing was traced; or autoGrouping put paths into the group around them because they are nested more than 32 deep; or an abutting trace has no seam fills because the image is nested 31 deep or the paths take about half of the anchor limit (less can be enough on an image stretched more one way than another); or the tracing has none of the image's text wrap options because wrapping text around it would take too much work)}",
            has_selection_or_ids,
            |s, p| trace_make(s, p, false)
        ),
        cmd!(
            "imageTrace.makeAndExpand",
            "Make and Expand",
            ["Object", "Image Trace"],
            None,
            "{…as imageTrace.make, byColor?: false (each color's paths in a group of their own, as imageTrace.expand)} same as imageTrace.make, then expand → {id, paths, anchors, colors, warnings: [text…] (as imageTrace.make)}",
            has_selection_or_ids,
            |s, p| trace_make(s, p, true)
        ),
        cmd!(
            "imageTrace.release",
            "Release",
            ["Object", "Image Trace"],
            None,
            "{id?, ids?: [id…] (instead of id; a group that is hidden, locked or on a locked artboard is refused)} put the source image back in place of Image Trace groups → {ids}",
            has_selection_or_ids,
            trace_release
        ),
        cmd!(
            "imageTrace.expand",
            "Expand",
            ["Object", "Image Trace"],
            None,
            "{id?, ids?: [id…] (instead of id; a group that is hidden, locked or on a locked artboard is refused), byColor?: false (each color's paths in a group of their own, named by the swatch the color links to or as #rrggbb, gradient fills in one group named Gradients; the groups stack by their lowest path and keep their paths' order; a color whose paths overlap another color's from above and below gets a group for each part, so the art draws the same; refused for a trace made with autoGrouping and for a trace with a live Pathfinder effect)} keep only the traced paths (drop the source image) → {ids, warning?: the source image had text wrap options that the paths lose because wrapping text around them would take too much work, warningDetails?: [the warning]}",
            has_selection_or_ids,
            trace_expand
        ),
        cmd!(
            "imageTrace.setView",
            "Image Trace View",
            [],
            None,
            "{id?|ids?: Image Trace objects (default: selection; one that is hidden, locked or on a locked artboard is refused), view: \"tracingResult\"|\"tracingResultWithOutlines\"|\"outlines\"|\"outlinesWithSourceImage\"|\"sourceImage\"|\"split\" (the source image on the part of the image left of a divider across it, and the tracing result everywhere else), split?: 0-1 (the divider: the fraction of the source image's width, from its left edge, that shows the image; kept as it was when omitted, 0.5 for a new one)} how they draw on screen; exports, printing and Expand keep the tracing result, and tracing again keeps the view and the divider → {ids, view, split (view split: the first object's divider)}",
            has_selection_or_ids,
            trace_set_view
        ),
        cmd!(query "imageTrace.presets", "Image Trace Presets", [], None, "{} → {presets: [{name, builtIn, params, enhanced: the params of the preset's enhanced version, null if it has none}], revision: grows each time the saved presets change} the built-in presets, then the saved ones (builtIn false, enhanced null); any of these names works as imageTrace.make's `preset`", always, |s, _| {
            let builtin = tr::presets().into_iter().map(|(n, p)| json!({ "name": n, "builtIn": true, "params": p, "enhanced": tr::enhanced_preset(n) }));
            let saved = s.prefs.trace_presets.iter().map(|p| json!({ "name": p.name, "builtIn": false, "params": p.params, "enhanced": null }));
            Ok(json!({ "presets": builtin.chain(saved).collect::<Vec<_>>(), "revision": s.trace_presets_revision() }))
        }),
        cmd!(
            query "imageTrace.presets.save",
            "Save Image Trace Preset",
            [],
            None,
            "{name?: (default: a new \"Tracing Preset N\"), newName?: rename the saved preset `name`, preset?: the preset to start from (default: the saved preset `name`, else Default), enhanced?, params?: {settings, as imageTrace.make takes them, over the preset's}} create or change a saved tracing preset, kept with the preferences (built-in ones can't change) → {name, params, created, renamedFrom: the name before `newName` changed it, else null}",
            always,
            trace_presets_save
        ),
        cmd!(
            query "imageTrace.presets.delete",
            "Delete Image Trace Preset",
            [],
            None,
            "{name} delete a saved tracing preset (built-in ones stay) → {deleted: name}",
            always,
            trace_presets_delete
        ),
        cmd!(
            query "imageTrace.presets.import",
            "Import Image Trace Presets",
            [],
            None,
            "{path? | data?: file text | dataBase64?, replace?: false (true: a preset whose name a saved preset has replaces that preset's settings; false: it is skipped), names?: [preset names in the file] (default: every preset in the file; only these are imported, and a name the file does not hold is an error)} add the presets of a .vctracepresets file (as imageTrace.presets.export writes, at most 4 MiB and 1,000 presets) to the saved ones → {imported: [names added], replaced: [names], skipped: [names]}; every preset is checked first, and a file with a built-in preset's or Custom's name, two presets of one name, a preset without a name or with settings imageTrace.presets.save refuses, or a newer version changes nothing",
            always,
            trace_presets_import
        ),
        cmd!(
            query "imageTrace.presets.export",
            "Export Image Trace Presets",
            [],
            None,
            "{names?: [saved preset names] (default: every saved preset; built-in ones are refused), path?} write the saved tracing presets as a .vctracepresets file (JSON: format, version 1, presets: [{name, params}]) → {path, count}; without path → {data: the file's text, count}; more than 1,000 presets, or a file over 4 MiB, is refused, as imageTrace.presets.import would refuse it",
            always,
            trace_presets_export
        ),
    ]
}

fn has_selection_or_ids(s: &Session) -> std::result::Result<(), String> {
    // Agents may pass ids explicitly; menus need a selection. Accept either (params are checked in run).
    has_doc(s)
}

fn has_multi_or_ids(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)
}

fn root_ids(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let ids = match named_ids(p)? {
        Some(v) => v,
        None => selected_roots(s)?,
    };
    if ids.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let d = &s.doc()?.doc;
    if let Some(bad_id) = ids.iter().find(|i| d.node(**i).is_none()) {
        return Err(EngineError::NoNode(*bad_id));
    }
    // Layers are containers, not objects.
    let ids: Vec<NodeId> = ids.into_iter().filter(|i| d.node(*i).is_some_and(|n| !n.is_layer())).collect();
    if ids.is_empty() {
        return Err(EngineError::Other("select objects, not layers".into()));
    }
    Ok(outermost(d, sorted_roots(d, &ids)))
}

/// [`root_ids`] with a compound path in place of a named path of it, as a selected one stands for its
/// compound path: for a command `cmd` that takes the objects out of the places they are in. A named
/// object that is hidden or locked, or on a locked artboard, is an error ([`editable_roots`]).
fn whole_root_ids(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let ids = root_ids(s, p)?;
    let d = &s.doc()?.doc;
    if named_ids(p)?.is_some() { editable_roots(d, &ids, cmd) } else { Ok(roots_in_paint_order(d, &ids)) }
}

/// [`root_ids`] with a compound path in place of a path of it, for Merge and Regions. The compound path
/// holds the paint, and its outline is that of all its paths. A named or selected member stands for its
/// compound path only when all its paths are editable, and is left out otherwise.
fn builder_root_ids(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let mut ids = root_ids(s, p)?;
    let st = s.doc()?;
    if named_ids(p)?.is_none() {
        // The selected objects themselves: the roots have the compound path in place of its paths.
        ids.clone_from(&st.selection.objects);
    }
    let d = &st.doc;
    let editable = d.editable();
    // Whether each compound path seen has only editable paths.
    let mut whole = std::collections::HashMap::new();
    ids.retain(|id| {
        let Some(up) = d.parent_of(*id) else { return true };
        *whole.entry(up).or_insert_with(|| match d.node(up).map(|n| &n.kind) {
            Some(NodeKind::Compound { children, .. }) => children.iter().all(|child| editable(child.id)),
            _ => true,
        })
    });
    Ok(roots_in_paint_order(d, &ids))
}

/// `ids` without individual compound path members that are hidden, locked, or on a locked artboard.
fn without_protected_members(d: &Document, mut ids: Vec<NodeId>) -> Vec<NodeId> {
    let editable = d.editable();
    let in_compound = |id: NodeId| d.parent_of(id).and_then(|up| d.node(up)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }));
    ids.retain(|id| !in_compound(*id) || editable(*id));
    ids
}

fn points_param(p: &Value, key: &str) -> Option<Vec<Point>> {
    p.get(key)?.as_array()?.iter().map(|v| Some(Point::new(v.get(0)?.as_f64()?, v.get(1)?.as_f64()?))).collect()
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!(ids.iter().map(|i| i.0).collect::<Vec<_>>())
}

fn finite(p: Point) -> bool {
    let limit = crate::coord_limit();
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= limit && p.y.abs() <= limit
}

fn fill_only(paint: Paint) -> Appearance {
    Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint))], ..Default::default() }
}

fn stroke_only(paint: Paint, width: f64) -> Appearance {
    Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(paint, width))], ..Default::default() }
}

// ---------- Shape Builder ----------

fn fill_param(s: &Session, p: &Value, cmd: &str) -> Result<Option<Paint>> {
    paint_param(s, p, "fill", cmd)
}

/// The paint `p` gives for `key` (`"#rrggbb"` or `{color|swatch|gradient|pattern|none}`), as `fill` is read.
fn paint_param(s: &Session, p: &Value, key: &str, cmd: &str) -> Result<Option<Paint>> {
    if let Some(v) = p.get(key) {
        super::paint::check_tint(v, cmd)?;
    }
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v @ Value::Object(o)) if ["color", "swatch", "gradient", "pattern", "none"].iter().any(|k| o.contains_key(*k)) => {
            // A paint key that gives no paint, such as `{"swatch": null}`, is an error.
            paint_from(s, v)?.map(Some).ok_or_else(|| bad(cmd, format!("bad {key} {v}")))
        }
        Some(Value::Object(o)) if o.contains_key("patternMatrix") => Err(bad(cmd, format!("{key}: `patternMatrix` goes with a `pattern`"))),
        Some(v) => color_value(v).map(|c| Some(Paint::solid(super::paint::new_color(s, p, c)))).ok_or_else(|| bad(cmd, format!("bad {key} {v}"))),
    }
}

/// Gap Detection length in points, bounded like Live Paint's custom gap size.
fn gap_param(p: &Value) -> f64 {
    let gap = f64_or(p, "gap", 0.0);
    if gap.is_finite() { gap.clamp(0.0, po::SHAPE_BUILDER_MAX_GAP) } else { 0.0 }
}

/// The Shift-drag marquee `rect: [x, y, width, height]`, as the point where the drag started
/// (`x`, `y`) and the opposite corner; the width and height may be negative.
fn marquee_param(p: &Value, cmd: &str) -> Result<Option<(Point, Point)>> {
    let Some(v) = p.get("rect").filter(|v| !v.is_null()) else { return Ok(None) };
    let corners = finite_numbers(v).map(|[x, y, w, h]| (Point::new(x, y), Point::new(x + w, y + h)));
    match corners {
        Some((a, b)) if finite(a) && finite(b) => Ok(Some((a, b))),
        _ => Err(bad(cmd, "rect must be [x, y, width, height]")),
    }
}

/// Remove the roots and insert `nodes` where the front-most root was. Returns the new ids.
/// (Roots go first: the new nodes may reuse their ids, e.g. Live Paint sources.)
fn replace_roots(d: &mut Document, roots: &[NodeId], nodes: Vec<Node>) -> Result<Vec<NodeId>> {
    let Some((&top, rest)) = roots.split_last() else { return Err(EngineError::Other("nothing selected".into())) };
    let ids = nodes.iter().map(|n| n.id).collect();
    let recorded = d.clipping_replacements.len();
    let mut replaced = Beside::replacing(d, roots);
    for r in rest {
        if d.node(*r).is_some() {
            replaced.put(d, *r, vec![])?;
        }
    }
    replaced.put(d, top, nodes)?;
    replaced.finish(d)?;
    // What a clipping path and other roots make is art, not the clipping path's replacement.
    if !rest.is_empty() {
        d.clipping_replacements.truncate(recorded);
    }
    Ok(ids)
}

/// What is left of path or compound path `src`: a copy of it with a fresh id and the geometry `path`
/// (a path for one subpath, else a compound path, as [`shape_node`] makes them). It keeps the rest
/// of `src`: its look, with gradients fitted to its bounds kept where they were on it, its name,
/// opacity mask and attributes, and its fill rule unless `rule` is given. What is left of a clip
/// group that the Shape Builder takes as one input ([`b::is_clip_input`]) is the group with `path`
/// as its clipping path ([`clip_remnant`]).
fn remnant(d: &mut Document, src: &Node, path: PathData, rule: Option<FillRule>) -> Node {
    if b::is_clip_input(d, src) {
        return clip_remnant(d, src, path, rule);
    }
    let own = match &src.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => FillRule::NonZero,
    };
    let shaped = shape_node(d, path, None);
    let mut n = src.clone();
    n.pin_gradients();
    n.id = shaped.id;
    n.kind = shaped.kind;
    if let NodeKind::Path { rule: r, .. } | NodeKind::Compound { rule: r, .. } = &mut n.kind {
        *r = rule.unwrap_or(own);
    }
    n
}

/// Copy clip group `src` with fresh IDs and internal connector bindings, clipped to `path`. The
/// clipping path keeps its name, look and attributes when it is a path or compound path that clips
/// by its own outline. In place of other art (type, a group, a path that an effect reshapes), the new
/// clipping path has no fill and no stroke. The fill rule is the one `src` clips by unless `rule` is
/// given.
fn clip_remnant(d: &mut Document, src: &Node, path: PathData, rule: Option<FillRule>) -> Node {
    let mut n = d.reid_with_connectors(src);
    let rule = rule.or(b::clip_area(d, src).map(|a| a.1));
    let Some((at, old)) = n.clipping_path_index().and_then(|i| Some((i, Arc::clone(n.children()?.get(i)?)))) else { return n };
    let mut mask = if b::clips_by_own_outline(&old) {
        remnant(d, &old, path, rule)
    } else {
        let mut mask = shape_node(d, path, None);
        mask.name.clone_from(&old.name);
        mask.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        if let NodeKind::Path { rule: r, .. } | NodeKind::Compound { rule: r, .. } = &mut mask.kind {
            *r = rule.unwrap_or(FillRule::NonZero);
        }
        mask
    };
    mask.id = old.id;
    mask.set_clipping_path(true);
    if let Some(slot) = n.children_mut().and_then(|c| c.get_mut(at)) {
        *slot = Arc::new(mask);
    }
    n
}

/// What [`replace_leaves`] replaces for the leaf at the end of `line` (from its layer down to it),
/// with `listed` the roots: the outermost Live Paint or Shaper group under the root, else the leaf.
/// With the groups from there up to the root, innermost first.
fn replaced_unit(d: &Document, listed: &HashSet<NodeId>, line: &[NodeId]) -> Option<(NodeId, Vec<NodeId>)> {
    let below = line.get(line.iter().position(|a| listed.contains(a))?..)?;
    let whole = below.iter().position(|a| d.node(*a).is_some_and(|n| is_live_paint(n) || n.extras().shaper.is_some()));
    let at = whole.unwrap_or(below.len().saturating_sub(1));
    Some((*below.get(at)?, below.get(..at)?.iter().rev().copied().collect()))
}

/// A member of a group replaced as a whole that stays as it is.
struct Kept {
    /// The groups around it inside that group, outermost first.
    line: Vec<NodeId>,
    node: Node,
}

/// A stretch of what goes in place of a group replaced as a whole.
enum UnitPart {
    /// Made in place of a leaf.
    Made(Vec<Node>),
    /// Members next to each other that stay.
    Kept(Vec<Kept>),
}

/// Clipping path `mask`, showing its fills (`shown.0`) and its strokes (`shown.1`) or not, that clips to the
/// same region. In a group of the pieces that a clipping path paints ([`vectorcraft_doc::NodeExtras::clip_pieces`])
/// each piece shows them or not. Art that paints nothing as a clipping path, such as any other group, stays
/// as it is. `around`: the effects on the clip group and on what it is in.
fn mask_showing(mask: &Node, shown: (bool, bool), around: Around) -> Node {
    match &mask.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => piece_showing(mask, shown, around),
        NodeKind::Group { clip: false, .. } if mask.extras().clip_pieces => piece_showing(mask, shown, around),
        _ => mask.clone(),
    }
}

/// The effects on the groups around a clipping path or a piece of one.
#[derive(Clone, Copy, Default)]
struct Around {
    /// A geometry effect, which can take the widths of the strokes.
    reshaped: bool,
    /// A Pathfinder effect, which can leave out what has no fill.
    cut: bool,
    /// A plug-in effect, which is given the paint of the fills and strokes and the widths of the strokes.
    plugin: bool,
    /// A Warp or Twist effect that measures the strokes that show ([`measures_strokes`]).
    measured: bool,
}

impl Around {
    /// These and the geometry effects on `n`, a group or layer around the clipping path or a piece of it.
    fn and_on(self, n: &Node) -> Self {
        use vectorcraft_render::effects::{has_geometry, has_plugin_effect};

        let effects = &n.appearance.effects;
        Self {
            reshaped: self.reshaped || has_geometry(effects),
            cut: self.cut,
            plugin: self.plugin || has_plugin_effect(n),
            measured: self.measured || measures_strokes(effects),
        }
    }
}

/// Is there a visible Warp or Twist among `effects` that measures a path with its strokes?
fn measures_strokes(effects: &[vectorcraft_doc::Effect]) -> bool {
    use vectorcraft_render::effects::{STROKE_BOUNDS, takes_stroke_bounds};

    effects.iter().any(|e| e.visible && takes_stroke_bounds(&e.id) && vectorcraft_doc::random_transform::flag(&e.params, STROKE_BOUNDS, false))
}

/// [`mask_showing`] for `piece`, a clipping path that paints or a piece of one. When an effect of a fill or
/// stroke or of a group around a path, or a plug-in effect of the path, takes part in the region, the path's
/// fills and strokes not shown stay in it without painting. The type path of type goes with the fills, as both
/// paint behind the clipped art.
fn piece_showing(piece: &Node, shown: (bool, bool), around: Around) -> Node {
    use vectorcraft_render::effects::{has_geometry, has_pathfinder, has_plugin_effect};

    if matches!(piece.kind, NodeKind::Group { clip: false, .. }) {
        let around = Around { cut: around.cut || has_pathfinder(piece), ..around.and_on(piece) };
        let mut n = piece.clone();
        for child in n.children_mut().into_iter().flatten() {
            *child = Arc::new(piece_showing(child, shown, around));
        }
        return n;
    }
    let is_path = matches!(piece.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let measured = around.measured || measures_strokes(&piece.appearance.effects);
    let around = Around { measured, plugin: around.plugin || has_plugin_effect(piece), ..around };
    if is_path && (around.reshaped || around.cut || around.plugin || piece.appearance.items.iter().any(|i| has_geometry(i.effects()))) {
        let mut n = piece.clone();
        for item in n.appearance.items.iter_mut().filter(|i| !if i.is_fill() { shown.0 } else { shown.1 }) {
            stop_painting(item, around);
        }
        return n;
    }
    let mut n = match shown {
        (true, true) => piece.clone(),
        (true, false) => piece.only_fills(),
        (false, true) => piece.only_strokes(),
        (false, false) => piece.only_fills().only_strokes(),
    };
    if shown.0
        && let (NodeKind::Text(copy), NodeKind::Text(own)) = (&mut n.kind, &piece.kind)
    {
        copy.type_path_paint.clone_from(&own.type_path_paint);
    }
    n
}

/// Make `item` of a clipping path paint nothing and keep its part in the region. A stroke is hidden with
/// its paint and width, which an Outline Stroke effect takes, and marked for a Warp or Twist that measures
/// the strokes that show. Without such an effect it has no mark, which would keep it in what the fills paint
/// ([`Node::only_fills`]) and give it to a plug-in effect there. With `around.cut`, a fill keeps its paint at
/// 0% opacity, as Pathfinder's Remove Unpainted Artwork leaves out what has no visible fill. With
/// `around.plugin`, a fill is hidden with its paint, which a plug-in effect is given.
fn stop_painting(item: &mut AppearanceItem, around: Around) {
    let measured = around.measured || measures_strokes(item.effects());
    *item.overprint_mut() = false;
    item.effects_mut().retain(|e| vectorcraft_render::effects::is_geometry(&e.id));
    match item {
        AppearanceItem::Fill(f) => {
            f.plate_source = None;
            if around.cut {
                f.opacity = 0.0;
            } else if around.plugin {
                f.visible = false;
            } else {
                f.paint = Paint::None;
            }
        }
        AppearanceItem::Stroke(s) => {
            s.plate_source = None;
            s.measure_in_clip_fill |= measured && s.visible && s.opacity > 0.0 && s.width > 0.0 && !s.paint.is_none();
            s.visible = false;
        }
    }
}

/// Copies of the members `kept`, next to each other in paint order, that show as they do now: those of
/// one clip group are together in one copy of it, with its clipping path but without the other members.
/// Only the groups in their lines from `depth` on count. `paints`: whether the copy of a clip group shows
/// its clipping path's fills, and its strokes. `around`: the effects on what the copies go into. The copies
/// have the ids of the originals.
fn clipped_copies(d: &Document, kept: &[Kept], depth: usize, paints: &dyn Fn(NodeId) -> (bool, bool), around: Around) -> Vec<Node> {
    let mut out = vec![];
    let mut left = kept;
    while let Some(first) = left.first() {
        let clip = |g: &NodeId| d.node(*g).filter(|n| n.clips()).cloned();
        let found = first.line.iter().enumerate().skip(depth).find_map(|(at, g)| Some((at, clip(g)?)));
        let Some((at, mut group)) = found else {
            out.push(first.node.clone());
            left = left.get(1..).unwrap_or_default();
            continue;
        };
        let (own, rest) = left.split_at(left.iter().take_while(|m| m.line.get(at) == Some(&group.id)).count());
        left = rest;
        // The clipping path stays among the members where it is.
        let mask_at = group.clipping_path_index().unwrap_or(0);
        let shown = paints(group.id);
        let inside = around.and_on(&group);
        if let Some(children) = group.children_mut() {
            let below: HashSet<NodeId> = children.iter().take(mask_at).map(|c| c.id).collect();
            let (before, after) = own.split_at(own.iter().take_while(|m| below.contains(m.line.get(at + 1).unwrap_or(&m.node.id))).count());
            let mask = children.get(mask_at).map(|mask| mask_showing(mask, shown, inside));
            let mut copies = clipped_copies(d, before, at + 1, paints, inside);
            copies.extend(mask);
            copies.extend(clipped_copies(d, after, at + 1, paints, inside));
            *children = copies.into_iter().map(Arc::new).collect();
        }
        out.push(group);
    }
    out
}

/// What goes in place of `unit`, a leaf or a group replaced as a whole: for each of its leaves, what
/// `lists` puts in its place (none: the leaf stays), and a copy of each leaf that stays and of each
/// member that is not a leaf ([`clipped_copies`]), in paint order. When something made comes between
/// two members of a clip group, the group has a copy on each side of it: the lowest one has the
/// clipping path's fills and the highest one its strokes, so neither paints twice.
fn unit_contents(d: &mut Document, unit: NodeId, lists: Vec<(NodeId, Option<Vec<Node>>)>) -> Vec<Node> {
    let mut members: Vec<NodeId> = d.node(unit).map(|n| b::builder_members(d, n).into_iter().map(|m| m.id).collect()).unwrap_or_default();
    let found: HashSet<NodeId> = members.iter().copied().collect();
    members.extend(lists.iter().map(|l| l.0).filter(|id| !found.contains(id)));
    let mut made: HashMap<NodeId, Option<Vec<Node>>> = lists.into_iter().collect();
    let paths = d.index_paths(members.iter().copied());
    let mut parts: Vec<UnitPart> = vec![];
    for id in members {
        let mut list = made.remove(&id).flatten();
        // A list that begins with the leaf itself adds to it.
        let stays = id != unit && list.as_ref().is_none_or(|l| l.first().is_some_and(|n| n.id == id));
        if stays && let Some(node) = d.node(id).cloned() {
            let line = paths.get(&id).and_then(|p| d.ancestry_at(p)).unwrap_or_default();
            let line = line.into_iter().skip_while(|a| *a != unit).skip(1).take_while(|a| *a != id).collect();
            let kept = Kept { line, node };
            if let Some(UnitPart::Kept(run)) = parts.last_mut() {
                run.push(kept);
            } else {
                parts.push(UnitPart::Kept(vec![kept]));
            }
            list = list.map(|l| l.into_iter().skip(1).collect());
        }
        parts.extend(list.filter(|l| !l.is_empty()).map(UnitPart::Made));
    }
    // The first and the last part that hold a copy of each clip group.
    let mut runs: HashMap<NodeId, (usize, usize)> = HashMap::new();
    for (k, part) in parts.iter().enumerate() {
        let UnitPart::Kept(kept) = part else { continue };
        for g in kept.iter().flat_map(|m| &m.line) {
            runs.entry(*g).or_insert((k, k)).1 = k;
        }
    }
    // The unit's own effects go with it, and those of what it is in stay around the copies.
    let above = d.ancestry(unit).unwrap_or_default();
    let around = above.iter().filter(|a| **a != unit).filter_map(|a| d.node(*a)).fold(Around::default(), Around::and_on);
    // The members that stay are copied together, so a connector stays attached to one in another part.
    // `order`: what each part made, and how many of the copies are its.
    let mut stay: Vec<Arc<Node>> = vec![];
    let mut order = vec![];
    for (k, part) in parts.into_iter().enumerate() {
        match part {
            UnitPart::Made(list) => order.push((list, 0)),
            UnitPart::Kept(kept) => {
                let paints = |g: NodeId| runs.get(&g).map_or((true, true), |(first, last)| (*first == k, *last == k));
                let copies = clipped_copies(d, &kept, 0, &paints, around);
                order.push((vec![], copies.len()));
                stay.extend(copies.into_iter().map(Arc::new));
            }
        }
    }
    let mut copies = d.reid_connector_parts(&stay).into_iter();
    let mut out = vec![];
    for (made, count) in order {
        out.extend(made);
        out.extend(copies.by_ref().take(count));
    }
    out
}

/// Put each list of `outs` in place of the leaf of `leaves` at the same index (none: the leaf stays
/// as it is), then remove the groups under `roots` that this leaves empty. A Live Paint or Shaper
/// group (the outermost one under the root) is replaced as a whole, by the lists of its leaves,
/// with a copy of each leaf that stays and of each member that is not a leaf: hidden, locked, or
/// clipped away whole ([`unit_contents`]). Other objects under the roots, such as type, hidden or
/// locked objects and clipping paths, stay where they are. Returns what to select: each root still
/// there, or what went in its place.
fn replace_leaves(d: &mut Document, roots: &[NodeId], leaves: &[Node], outs: Vec<Option<Vec<Node>>>) -> Result<Vec<NodeId>> {
    let listed: HashSet<NodeId> = roots.iter().copied().collect();
    let paths = d.index_paths(leaves.iter().map(|l| l.id));
    // Each leaf's unit (the leaf, or the group replaced as a whole) and the groups from the unit's
    // parent up to its root, innermost first.
    let mut places: Vec<(NodeId, Vec<NodeId>)> = vec![];
    for leaf in leaves {
        let line = paths.get(&leaf.id).and_then(|p| d.ancestry_at(p)).unwrap_or_default();
        places.push(replaced_unit(d, &listed, &line).unwrap_or_else(|| (leaf.id, vec![])));
    }
    // (unit, groups above it, what goes in place of each of its leaves); a unit's leaves are next to
    // each other, in paint order.
    type Unit = (NodeId, Vec<NodeId>, Vec<(NodeId, Option<Vec<Node>>)>);
    let mut units: Vec<Unit> = vec![];
    for ((leaf, out), (unit, above)) in leaves.iter().zip(outs).zip(places) {
        match units.last_mut() {
            Some(u) if u.0 == unit => u.2.push((leaf.id, out)),
            _ => units.push((unit, above, vec![(leaf.id, out)])),
        }
    }
    units.retain(|u| u.2.iter().any(|(_, out)| out.is_some()));
    let ids: Vec<NodeId> = units.iter().map(|u| u.0).collect();
    let mut replaced = Beside::replacing(d, &ids);
    let mut put: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut emptied = vec![];
    for (unit, above, lists) in units {
        let list = unit_contents(d, unit, lists);
        if list.is_empty() {
            emptied.push(above);
        }
        let list = as_one_key(d, unit, list);
        put.insert(unit, list.iter().map(|n| n.id).collect());
        replaced.put(d, unit, list)?;
    }
    replaced.finish(d)?;
    // A group goes only when nothing is left in it.
    for above in emptied {
        for g in above {
            match d.node(g) {
                None => continue,
                Some(n) if !n.is_layer() && n.children().is_some_and(|c| c.is_empty()) => {
                    d.remove(g)?;
                }
                Some(_) => break,
            }
        }
    }
    Ok(roots.iter().flat_map(|r| put.get(r).cloned().unwrap_or_else(|| d.node(*r).map(|_| vec![*r]).unwrap_or_default())).collect())
}

// ---------- Live Paint ----------

/// The source nodes a root contributes (a Live Paint group contributes its own sources).
fn source_nodes(n: &Node) -> Vec<Arc<Node>> {
    if is_live_paint(n) { b::sources(n).and_then(|g| g.children().cloned()).unwrap_or_default() } else { vec![Arc::new(n.clone())] }
}

/// Does appearance row `i` draw: it is shown, has paint and an opacity above 0, and a stroke also
/// has a weight above 0?
fn row_draws(i: &AppearanceItem) -> bool {
    match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none() && f.opacity > 0.0,
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.opacity > 0.0 && s.width > 0.0,
    }
}

/// What a source path gives the faces and edges made from it.
struct SourceStyle {
    /// The fill rows that draw, in paint order (none when the path's opacity is 0).
    fills: Vec<AppearanceItem>,
    /// The stroke rows that draw, in paint order (none when the path's opacity is 0).
    strokes: Vec<AppearanceItem>,
    /// The top stroke's weight, for an edge given no stroke that draws.
    width: f64,
    opacity: f32,
    blend: BlendMode,
    /// The path's own outline when a clipping path cuts it.
    outline: Option<PathData>,
    /// Bounds of the visible path, expanded by [`ON_SOURCE`].
    bounds: Option<Rect>,
    own_tracks: OnceCell<Vec<Track>>,
    shown_tracks: OnceCell<Vec<Track>>,
}

impl SourceStyle {
    fn own_tracks(&self, shown: &PathData) -> &[Track] {
        self.own_tracks.get_or_init(|| self.outline.as_ref().unwrap_or(shown).subpaths.iter().map(Track::new).collect())
    }

    /// Does the source's own outline run here where its masks show it?
    fn shows_outline_at(&self, shown: &PathData, p: Point) -> bool {
        if !self.bounds.is_some_and(|b| p.x >= b.x0 && p.x <= b.x1 && p.y >= b.y0 && p.y <= b.y1) {
            return false;
        }
        let follows = |tracks: &[Track]| tracks.iter().any(|t| !t.places(p).is_empty());
        follows(self.own_tracks(shown))
            && (self.outline.is_none() || follows(self.shown_tracks.get_or_init(|| shown.subpaths.iter().map(Track::new).collect())))
    }

    /// Cut an edge where the source of its stroke changes.
    fn edge_parts(edge: PathData, key: usize, shapes: &[po::Shape], styles: &[Self]) -> Vec<(PathData, Option<usize>)> {
        if styles[key].outline.is_none() {
            return vec![(edge, Some(key))];
        }
        let source_at = |sp: &SubPath, k| {
            let p = kurbo::ParamCurve::eval(&sp.segment(k), 0.5);
            if styles[key].own_tracks(&shapes[key].path).iter().any(|t| !t.places(p).is_empty()) {
                return Some(key);
            }
            (0..key).rev().find(|&i| !styles[i].strokes.is_empty() && styles[i].shows_outline_at(&shapes[i].path, p))
        };
        let mut parts = vec![];
        for sp in &edge.subpaths {
            let sources: Vec<_> = (0..sp.segment_count()).map(|k| source_at(sp, k)).collect();
            let before = |k: usize| if k > 0 { sources.get(k - 1) } else { sources.last().filter(|_| sp.closed) };
            let cuts = sources.iter().enumerate().filter(|(k, now)| before(*k).is_some_and(|b| b != *now)).map(|(k, _)| k).collect();
            for part in sp.cut_at(&cuts) {
                let source = (part.segment_count() > 0).then(|| source_at(&part, 0)).flatten();
                parts.push((PathData::new(vec![part]), source));
            }
        }
        parts
    }

    /// The style of source path `n`: its rows keep their order and settings, gradients fitted to
    /// its bounds keep that fit, and the strokes' pen pressure, tilt, bearing and rotation stay
    /// with the path.
    fn of(n: &Node, shown: &PathData) -> Self {
        let mut a = (*n.appearance).clone().without_pressure();
        if a.has_unplaced_gradient()
            && let Some(bounds) = n.geometric_bounds()
        {
            a.pin_gradients(bounds);
        }
        let width = a.stroke().map_or(1.0, |s| s.width);
        let (mut fills, mut strokes) = (vec![], vec![]);
        if n.opacity > 0.0 {
            for i in a.items.into_iter().filter(row_draws) {
                if i.is_fill() { fills.push(i) } else { strokes.push(i) }
            }
        }
        let bounds = shown.bounds().map(|b| b.inflate(ON_SOURCE, ON_SOURCE));
        Self {
            fills,
            strokes,
            width,
            opacity: n.opacity,
            blend: n.blend,
            outline: None,
            bounds,
            own_tracks: OnceCell::new(),
            shown_tracks: OnceCell::new(),
        }
    }

    /// Give part `n` the rows `rows` of this source with its opacity and blending mode; with no
    /// rows, `n` keeps the unpainted row it has.
    fn paint(&self, n: &mut Node, rows: &[AppearanceItem]) {
        if rows.is_empty() {
            return;
        }
        n.appearance = Appearance { items: rows.to_vec(), ..Default::default() }.into();
        n.opacity = self.opacity;
        n.blend = self.blend;
    }
}

/// How far, in points, a place on an edge may be from its source path and still be on it.
const ON_SOURCE: f64 = 0.05;

/// Does stroke row `i` have settings that depend on where along its path a piece of it lies or
/// which way it runs: dashes, arrowheads, a width profile, a brush, or a gradient along or across
/// the stroke?
fn depends_on_place(i: &AppearanceItem) -> bool {
    matches!(i, AppearanceItem::Stroke(s) if s.dash.is_some() || s.start_arrow.is_some() || s.end_arrow.is_some() || s.profile.is_some() || s.brush.is_some() || s.gradient_mode != vectorcraft_doc::StrokeGradientMode::Within)
}

/// One subpath's segments with the length along it where each starts, then its whole length, and
/// a grid of square cells listing the segments whose bounds, grown by [`ON_SOURCE`], reach into
/// each cell, so finding the segments near a point does not look at every segment.
struct Track {
    segs: Vec<kurbo::PathSeg>,
    at: Vec<f64>,
    closed: bool,
    cell: f64,
    grid: HashMap<(i64, i64), Vec<usize>>,
    /// Segments that reach into more than [`Track::MAX_CELLS`] cells, or that come after the grid
    /// holds [`Track::CELLS_PER_SEGMENT`] entries per segment, looked at for every point.
    wide: Vec<usize>,
}

impl Track {
    const ACCURACY: f64 = 1e-4;
    const MAX_CELLS: i64 = 4096;
    const CELLS_PER_SEGMENT: usize = 16;

    fn new(sp: &SubPath) -> Self {
        use kurbo::{ParamCurveArclen, Shape as _};
        let mut bp = kurbo::BezPath::new();
        sp.to_bezpath_into(&mut bp);
        let segs: Vec<kurbo::PathSeg> = bp.segments().collect();
        let mut at = Vec::with_capacity(segs.len() + 1);
        let mut len = 0.0;
        for s in &segs {
            at.push(len);
            len += s.arclen(Self::ACCURACY);
        }
        at.push(len);
        let boxes: Vec<kurbo::Rect> = segs.iter().map(|s| s.bounding_box().inflate(ON_SOURCE, ON_SOURCE)).collect();
        // Cells about as wide as an average segment's bounds.
        let mean = boxes.iter().map(|b| b.width().max(b.height())).sum::<f64>() / boxes.len().max(1) as f64;
        let cell = if mean.is_finite() { mean.max(4.0 * ON_SOURCE) } else { 4.0 * ON_SOURCE };
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        let mut wide = vec![];
        // The grid holds at most this many entries in all.
        let mut budget = boxes.len().saturating_mul(Self::CELLS_PER_SEGMENT);
        for (k, b) in boxes.iter().enumerate() {
            let (x0, y0) = Self::cell_of(Point::new(b.x0, b.y0), cell);
            let (x1, y1) = Self::cell_of(Point::new(b.x1, b.y1), cell);
            let cells = x1.saturating_sub(x0).saturating_add(1).saturating_mul(y1.saturating_sub(y0).saturating_add(1));
            let Some(cells) = usize::try_from(cells).ok().filter(|&c| cells <= Self::MAX_CELLS && c <= budget) else {
                wide.push(k);
                continue;
            };
            budget -= cells;
            for x in x0..=x1 {
                for y in y0..=y1 {
                    grid.entry((x, y)).or_default().push(k);
                }
            }
        }
        Self { segs, at, closed: sp.closed, cell, grid, wide }
    }

    fn cell_of(p: Point, cell: f64) -> (i64, i64) {
        ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64)
    }

    fn len(&self) -> f64 {
        self.at.last().copied().unwrap_or(0.0)
    }

    /// The lengths along the subpath to each of its segments' places nearest `p` that are within
    /// [`ON_SOURCE`] of it (more than one where the subpath passes `p` again).
    fn places(&self, p: Point) -> Vec<f64> {
        use kurbo::{ParamCurve, ParamCurveArclen, ParamCurveNearest};
        let near = self.grid.get(&Self::cell_of(p, self.cell)).map(Vec::as_slice).unwrap_or_default();
        let mut out = vec![];
        for &k in near.iter().chain(&self.wide) {
            let Some(s) = self.segs.get(k) else { continue };
            let n = s.nearest(p, 1e-9);
            if n.distance_sq <= ON_SOURCE * ON_SOURCE {
                out.push(self.at.get(k).copied().unwrap_or(0.0) + s.subsegment(0.0..n.t).arclen(Self::ACCURACY));
            }
        }
        out
    }

    /// The signed length from `a` to `b` along the subpath (the shorter way round a closed one).
    fn step(&self, a: f64, b: f64) -> f64 {
        let (d, len) = (b - a, self.len());
        if self.closed && len > 0.0 { d - len * (d / len).round() } else { d }
    }

    /// Of `places`, the one nearest along the subpath to `target`.
    fn nearest(&self, places: &[f64], target: f64) -> Option<f64> {
        places.iter().copied().min_by(|x, y| self.step(*x, target).abs().total_cmp(&self.step(*y, target).abs()))
    }
}

/// Where edge `edge` runs along its source path, whose subpaths' tracks are `tracks`: the length
/// along the source subpath to the edge's start, whether the edge starts at that subpath's start and
/// ends at its end (an open subpath), and whether it runs the whole subpath. The middle of the
/// edge's first segment places it, and its ends are taken where they lie that far along the source,
/// so a path that passes a point twice is told apart. An edge that runs against the direction of its
/// source is reversed first, and a closed edge as long as its closed source is started at the anchor
/// where its source starts (one with no anchor there, or a shorter loop cut from a source that
/// crosses itself, does not count as running the whole subpath). `None` when the edge is
/// not a single piece found on the source.
fn edge_run(tracks: &[Track], edge: &mut PathData) -> Option<(f64, bool, bool, bool)> {
    use kurbo::{ParamCurve, ParamCurveArclen};
    let [sp] = edge.subpaths.as_slice() else { return None };
    if sp.segment_count() == 0 {
        return None;
    }
    let (a, z) = (sp.anchors.first()?.p, if sp.closed { sp.anchors.first()?.p } else { sp.anchors.last()?.p });
    let first = sp.segment(0);
    let mid = first.eval(0.5);
    let half = first.subsegment(0.0..0.5).arclen(Track::ACCURACY);
    let length = sp.anchor_arc_positions().last().copied().unwrap_or(0.0);
    let edge_closed = sp.closed;
    // (how far off the fit is, track, start, end, runs forward) for the subpath that fits best.
    let mut found: Option<(f64, &Track, f64, f64, bool)> = None;
    for track in tracks {
        // The start lies half the first segment before its middle along the source, or after it
        // when the edge runs the other way: take the place and way that fit best.
        let starts_at = track.places(a);
        let mut best: Option<(f64, f64, bool)> = None;
        for pm in track.places(mid) {
            for forward in [true, false] {
                let Some(pa) = track.nearest(&starts_at, if forward { pm - half } else { pm + half }) else { continue };
                let miss = (if forward { track.step(pa, pm) } else { track.step(pm, pa) } - half).abs();
                if best.is_none_or(|(m, _, _)| miss < m) {
                    best = Some((miss, pa, forward));
                }
            }
        }
        let Some((miss, pa, forward)) = best else { continue };
        let target = if forward { pa + length } else { pa - length };
        let Some(pz) = track.nearest(&track.places(z), target) else { continue };
        let miss = miss + track.step(pz, target).abs();
        if found.is_none_or(|(m, ..)| miss < m) {
            found = Some((miss, track, pa, pz, forward));
        }
    }
    let (_, track, pa, pz, forward) = found?;
    let (from, to) = if forward { (pa, pz) } else { (pz, pa) };
    if !forward {
        edge.reverse();
    }
    let open = !track.closed;
    let starts = open && from <= ON_SOURCE;
    let ends = open && to >= track.len() - ON_SOURCE;
    if open {
        return Some((from, starts, ends, starts && ends));
    }
    // A closed edge runs the whole closed subpath, from the anchor the planar map starts it at.
    // Start it at the anchor where the source starts, so settings that follow the path begin there.
    let start = track.segs.first().map(|s| s.start())?;
    let moved = edge_closed
        && (length - track.len()).abs() <= ON_SOURCE.max(track.len() * 1e-4)
        && edge.subpaths.first_mut().is_some_and(|sp| match sp.anchors.iter().position(|a| a.p.distance(start) <= ON_SOURCE) {
            Some(k) => {
                sp.anchors.rotate_left(k);
                true
            }
            None => false,
        });
    Some((if moved { 0.0 } else { from }, false, false, moved))
}

/// Fit stroke row `row` of a source path to an edge cut from it, which runs as [`edge_run`] says
/// (`None`: not known): its dashes go on from where the edge starts along the source, with the
/// lengths set and without the fit of dashes aligned to corners and path ends, its arrowheads stay only at the source's own ends, and its width profile and brush, which spread
/// over the whole path, stay only on an edge that runs the whole path.
fn fit_to_edge(row: &mut AppearanceItem, run: Option<(f64, bool, bool, bool)>) {
    let AppearanceItem::Stroke(s) = row else { return };
    let (from, starts, ends, whole) = run.unwrap_or((0.0, false, false, false));
    if !whole {
        if let Some(d) = &mut s.dash
            && run.is_some()
        {
            d.offset += from;
            d.align_corners = false;
        }
        s.profile = None;
        s.profile_start = 0.0;
        s.brush = None;
        s.clear_brush_options();
    }
    if !starts {
        s.start_arrow = None;
    }
    if !ends {
        s.end_arrow = None;
    }
}

/// The planar map's inputs from `sources` (paths and compound paths, back → front), with the
/// style of each. A path in a clip group among the sources is cut to where the clipping path shows
/// it, with inline graphics in clipping type measured from the symbols of `d`; a failed cut leaves an
/// empty shape.
fn source_shapes(d: &Document, sources: &[Arc<Node>]) -> (Vec<po::Shape>, Vec<SourceStyle>) {
    let mut shown = vec![];
    for n in sources {
        b::shown_paths(d, n, &mut shown);
    }
    let shown = shown.into_iter().filter(|s| !s.path.is_empty() || s.uncut).enumerate();
    shown
        .map(|(i, s)| {
            let outline = if s.cut { b::node_outline(s.leaf).map(|o| o.0) } else { None };
            let style = SourceStyle { outline, ..SourceStyle::of(s.leaf, &s.path) };
            (po::Shape::new(s.path, s.rule, i as u64), style)
        })
        .unzip()
}

const LIVE_PAINT_CUT_FAILED: &str = "Live Paint: could not cut a path to its clipping mask";

/// Read the sources and report any failed clipping cut.
fn checked_source_shapes(d: &Document, sources: &[Arc<Node>]) -> Result<(Vec<po::Shape>, Vec<SourceStyle>)> {
    let (shapes, styles) = source_shapes(d, sources);
    if shapes.iter().any(|s| s.path.is_empty()) {
        return Err(EngineError::Other(LIVE_PAINT_CUT_FAILED.into()));
    }
    Ok((shapes, styles))
}

/// The Live Paint status when its map or its gap search passes the work limit.
fn lp_too_many(e: po::TooManyPieces) -> EngineError {
    EngineError::Other(format!("Live Paint: {e} to paint"))
}

/// The Shape Builder and Fill Area error when the gap search passes its work limit
/// ([`b::gap_search_limited`]), so some gaps up to the Gap Length would stay open: what their tools
/// show while hovering ([`b::GAPS_LIMITED`]).
fn sb_gaps_too_many() -> EngineError {
    EngineError::Other(b::GAPS_LIMITED.into())
}

/// Planar map children (sources group, faces, edges) for `sources`; with `max_gap` (Gap
/// Detection), paint stops at the gaps up to that wide.
fn build_children(d: &mut Document, sources: Vec<Arc<Node>>, max_gap: Option<f64>) -> Result<(Vec<Arc<Node>>, usize, usize)> {
    let (shapes, styles) = checked_source_shapes(d, &sources)?;
    if shapes.is_empty() {
        return Err(EngineError::Other("Live Paint: select paths or compound paths".into()));
    }
    let mut children: Vec<Arc<Node>> = vec![];
    let gid = d.alloc_id();
    let mut src_group = Node::group(gid, sources);
    src_group.name = Some(SOURCES_NAME.into());
    src_group.visible = false;
    children.push(Arc::new(src_group));
    // Every path is an edge, open ones included; faces are the areas they enclose.
    let (regs, edges) = match max_gap {
        Some(gap) => {
            let (regs, edges, _) = po::try_live_paint_with_gaps(&shapes, gap).map_err(lp_too_many)?;
            (regs, edges)
        }
        None => po::try_live_paint(&shapes).map_err(lp_too_many)?,
    };
    if regs.is_empty() && edges.is_empty() {
        return Err(EngineError::Other("Live Paint: these paths are too degenerate to paint".into()));
    }
    let nfaces = regs.len();
    for r in regs {
        let id = d.alloc_id();
        let mut n = Node::path(id, r.path, fill_only(Paint::None));
        n.name = Some(FACE_NAME.into());
        // The front-most covering source with a fill that draws gives the face its fill rows.
        if let Some(s) = r.sources.iter().rev().filter_map(|&t| styles.get(t)).find(|s| !s.fills.is_empty()) {
            s.paint(&mut n, &s.fills);
        }
        children.push(Arc::new(n));
    }
    let before = children.len();
    children.extend(edges.into_iter().flat_map(|edge| painted_edges(d, edge, &shapes, &styles)));
    let nedges = children.len() - before;
    Ok((children, nfaces, nedges))
}

/// Paint each edge part with the stroke of the source that runs along it.
fn painted_edges(d: &mut Document, edge: po::Shape, shapes: &[po::Shape], styles: &[SourceStyle]) -> Vec<Arc<Node>> {
    let key = edge.key as usize;
    let Some(top) = styles.get(key) else { return vec![] };
    SourceStyle::edge_parts(edge.path, key, shapes, styles)
        .into_iter()
        .map(|(mut path, source)| {
            let style = source.map_or(top, |i| &styles[i]);
            let mut rows = source.map_or_else(Vec::new, |_| style.strokes.clone());
            if rows.iter().any(depends_on_place) {
                let run = edge_run(style.own_tracks(&shapes[source.unwrap_or(key)].path), &mut path);
                for row in &mut rows {
                    fit_to_edge(row, run);
                }
            }
            let mut n = Node::path(d.alloc_id(), path, stroke_only(Paint::None, style.width));
            n.name = Some(EDGE_NAME.into());
            style.paint(&mut n, &rows);
            Arc::new(n)
        })
        .collect()
}

/// Give the faces and edges of `g`, a Live Paint group made again from the sources of `old`, the
/// look of `old`'s face or edge where they lie: each face takes everything but the outline (its
/// appearance, none included, its transparency and the rest) of the old face its inside point is
/// in, and each edge that of the old edge its middle lies on, with the old edge's stroke rows fitted
/// to the part of it the new edge runs, as [`fit_to_edge`] fits a source's rows. Faces and edges
/// where `old` had none keep the paint of their sources.
fn repaint_from(g: &mut Node, old: &Node) {
    /// How far an edge's middle may be from the old edge it lies on.
    const ON_EDGE: f64 = 1e-3;
    let Some(ch) = g.children_mut() else { return };
    for c in ch.iter_mut() {
        let Some(pd) = c.path_data() else { continue };
        let was = match c.name.as_deref() {
            Some(FACE_NAME) => po::interior_point(pd).and_then(|pt| face_at(old, pt)),
            Some(EDGE_NAME) => pd
                .subpaths
                .first()
                .filter(|sp| sp.segment_count() > 0)
                .and_then(|sp| edge_near(old, kurbo::ParamCurve::eval(&sp.segment(0), 0.5), ON_EDGE)),
            _ => None,
        };
        if let Some(was) = was {
            let mut n = (**was).clone();
            // Gradients fitted to the old outline keep that fit on the new one.
            n.pin_gradients();
            n.id = c.id;
            n.kind = c.kind.clone();
            n.bbox_angle = c.bbox_angle;
            // An edge cut from the old one takes the old edge's dashes, arrowheads, width profile
            // and brush as they fall on its part of the old edge.
            if c.name.as_deref() == Some(EDGE_NAME)
                && let Some(old_path) = was.path_data()
            {
                fit_to_old_edge(&mut n, old_path);
            }
            *c = Arc::new(n);
        }
    }
}

/// Fit the stroke rows of edge `n`, which it took from an old edge whose outline is `old`, to the
/// part of the old edge that `n` runs, as [`fit_to_edge`] fits a source's rows to an edge cut from
/// it; `n` is reversed when it runs against the old edge.
fn fit_to_old_edge(n: &mut Node, old: &PathData) {
    if !n.appearance.items.iter().any(depends_on_place) {
        return;
    }
    let tracks: Vec<Track> = old.subpaths.iter().map(Track::new).collect();
    let run = n.path_data_mut().and_then(|path| edge_run(&tracks, path));
    let mut a = (*n.appearance).clone();
    for r in &mut a.items {
        fit_to_edge(r, run);
    }
    n.appearance = a.into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{StrokeLayer, WidthProfile};

    #[test]
    fn partial_edge_clears_profile_and_profile_start() {
        let mut st = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 6.0);
        st.profile = Some(WidthProfile::lens());
        st.profile_start = 0.35;
        let mut row = AppearanceItem::Stroke(st);
        fit_to_edge(&mut row, Some((10.0, true, false, false)));
        let AppearanceItem::Stroke(s) = row else { panic!("expected stroke item") };
        assert!(s.profile.is_none());
        assert_eq!(s.profile_start, 0.0);
    }

    /// A clipping path whose fill or stroke has an effect that reshapes what it clips to clips to the same
    /// region without the paint of either.
    #[test]
    fn a_clipping_path_without_its_paint_clips_to_the_same_region() {
        use kurbo::Shape as _;

        let outline = craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0));
        let black = || Paint::solid(Color::BLACK);
        for effect_on in [0, 1] {
            let mut mask = Node::path(NodeId(1), outline.clone(), Appearance::basic(black(), black(), 1.0));
            mask.set_clipping_path(true);
            let offset = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 20.0}), visible: true };
            mask.appearance.items[effect_on].effects_mut().push(offset);
            let region = |n: &Node| vectorcraft_render::effects::clip_outline(n).unwrap().0.bounding_box();
            assert!((region(&mask).x0 - 30.0).abs() < 1e-6, "the effect grows the region: {:?}", region(&mask));
            for shown in [(true, true), (true, false), (false, true), (false, false)] {
                let copy = mask_showing(&mask, shown, Around::default());
                assert_eq!((copy.appearance.has_drawn_fill(), copy.appearance.has_drawn_stroke()), shown, "effect on {effect_on}");
                assert!((region(&copy).x0 - 30.0).abs() < 1e-6, "effect on {effect_on}, {shown:?}: {:?}", region(&copy));
            }
        }
    }

    const SHOWN: [(bool, bool); 4] = [(true, true), (true, false), (false, true), (false, false)];

    /// The pieces that a clipping path paints, at every depth of their group, show only the fills or strokes
    /// asked for and clip to the same region, also when an effect of the group or of a fill takes the
    /// strokes' widths, or Divide leaves out what has no fill. A group that paints nothing as a clipping path
    /// keeps the paint of its members.
    #[test]
    fn a_group_of_clipping_pieces_shows_fills_and_strokes_apart() {
        use kurbo::Shape as _;

        let outline = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 50.0, x + 100.0, 150.0));
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0);
        let part = Node::path(NodeId(1), outline(200.0), Appearance::default());
        let mut compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(part)], rule: FillRule::NonZero });
        compound.appearance = look().into();
        let nested = Node::group(NodeId(3), vec![Arc::new(compound)]);
        let path = Node::path(NodeId(4), outline(50.0), look());
        let plain = Node::group(NodeId(5), vec![Arc::new(path), Arc::new(nested)]);
        let mut pieces = plain.clone();
        pieces.extras_mut().clip_pieces = true;
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let mut outlined = pieces.clone();
        outlined.appearance.effects.push(effect("path.outlineStroke", json!({})));
        let mut divided = pieces.clone();
        divided.appearance.effects.push(effect("pathfinder.divide", json!({"removeUnpainted": true})));
        let mut path = Node::path(NodeId(4), outline(50.0), look());
        path.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap().effects_mut().push(effect("path.outlineStroke", json!({})));
        let mut outlined_fill = Node::group(NodeId(5), vec![Arc::new(path)]);
        outlined_fill.extras_mut().clip_pieces = true;
        let region = |n: &Node| vectorcraft_render::effects::clip_outline(n).unwrap().0.bounding_box();
        let drawn = |part: Option<Node>, draws: fn(&Appearance) -> bool| {
            let mut found = false;
            if let Some(part) = part {
                part.walk(&mut |n| found |= draws(&n.appearance));
            }
            found
        };
        let masks = [
            ("no effect", &pieces, 50.0, 300.0),
            ("Outline Stroke on the group", &outlined, 40.0, 310.0),
            ("Divide on the group", &divided, 50.0, 300.0),
            ("Outline Stroke on a fill", &outlined_fill, 40.0, 160.0),
        ];
        for (what, mask, left, right) in masks {
            for shown in SHOWN {
                let copy = mask_showing(mask, shown, Around::default());
                let paint = copy.clip_paint();
                let paints = (drawn(paint.fill, Appearance::has_drawn_fill), drawn(paint.stroke, Appearance::has_drawn_stroke));
                assert_eq!(paints, shown, "{what}");
                let b = region(&copy);
                assert!((b.x0 - left).abs() < 0.05 && (b.x1 - right).abs() < 0.05, "{what}, {shown:?}: {b:?}");
            }
        }
        assert_eq!(mask_showing(&plain, (false, true), Around::default()), plain);
    }

    /// A clipping path that a plug-in effect reshapes by its fills and strokes, with the effect on the path or
    /// on the group of its pieces, clips to the same region whichever of them its copy shows. What the copy
    /// paints has the shape that it has in the clipping path. A plug-in on the path is given the hidden rows
    /// too, so it draws the shape of the region. One on the group is given the fills without the strokes and the
    /// strokes without the fills. The plug-in draws `large` when it is given what it looks for, a fill with a
    /// paint or a stroke, and `small` when not.
    #[test]
    fn a_plug_in_effect_of_a_clipping_path_is_given_the_fills_and_strokes_that_its_copy_hides() {
        use kurbo::Shape as _;
        use vectorcraft_plugins::{registry, wat as tpl};

        let square = |side: f64| craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
        let output = |side: f64| json!({"objects": [{"path": square(side)}]}).to_string();
        let (large, small) = (output(80.0), output(20.0));
        let region = |n: &Node| vectorcraft_render::effects::clip_outline(n).unwrap().0.bounding_box().width();
        // The plug-ins, and how wide what the fills and what the strokes of the pieces paint is.
        let cases = [("test.engine.clipcopyfills", r#""fills":[{"#, [80.0, 20.0]), ("test.engine.clipcopystrokes", r#""strokes":[{"#, [20.0, 80.0])];
        for (id, needle, [fills, strokes]) in cases {
            let module = tpl::when_given_else(&tpl::manifest(id, "effect", "{}"), tpl::Given::Input, needle, &large, &small);
            registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
            let effect = vectorcraft_doc::Effect { id: format!("plugin.{id}"), params: json!({}), visible: true };
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 6.0);
            let plain = Node::path(NodeId(1), square(50.0), look);
            let mut path = plain.clone();
            path.appearance.effects.push(effect.clone());
            path.set_clipping_path(true);
            let mut pieces = Node::group(NodeId(2), vec![Arc::new(plain)]);
            pieces.extras_mut().clip_pieces = true;
            pieces.appearance.effects.push(effect);
            for (what, mask, [fills, strokes]) in [("path", &path, [80.0, 80.0]), ("pieces", &pieces, [fills, strokes])] {
                assert!((region(mask) - 80.0).abs() < 1e-6, "{id}, {what}: the plug-in is given the paint: {}", region(mask));
                for shown in SHOWN {
                    let copy = mask_showing(mask, shown, Around::default());
                    assert!((region(&copy) - 80.0).abs() < 1e-6, "{id}, {what}, {shown:?}: {}", region(&copy));
                    let paint = copy.clip_paint();
                    let painted = [paint.fill, paint.stroke].map(|part| part.map(|n| region(&n).round()));
                    assert_eq!(painted, [shown.0.then_some(fills), shown.1.then_some(strokes)], "{id}, {what}, {shown:?}");
                }
            }
            registry::remove(id);
        }
    }

    /// The copies of a clip group that go on both sides of a new shape clip to the same region when a plug-in
    /// effect of the clip group, or of a group around the Shaper group, takes the clipping path's stroke. Only
    /// the upper copy shows that stroke.
    #[test]
    fn a_plug_in_effect_around_a_clipping_path_is_given_the_stroke_that_its_copy_hides() {
        use kurbo::Shape as _;
        use vectorcraft_plugins::{registry, wat as tpl};

        let square = |side: f64| craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
        let output = |side: f64| json!({"objects": [{"path": square(side)}]}).to_string();
        let id = "test.engine.clipcopyaround";
        let module = tpl::when_given_else(&tpl::manifest(id, "effect", "{}"), tpl::Given::Input, r#""strokes":[{"#, &output(80.0), &output(20.0));
        registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
        let effect = vectorcraft_doc::Effect { id: format!("plugin.{id}"), params: json!({}), visible: true };
        for on_clip_group in [true, false] {
            let mut d = Document::new(400.0, 400.0);
            let mut path = |fill: Paint| Node::path(d.alloc_id(), square(50.0), Appearance::basic(fill, Paint::solid(Color::BLACK), 6.0));
            let [source, low, mid, high, made] = std::array::from_fn(|_| path(Paint::None));
            let mut mask = path(Paint::solid(Color::BLACK));
            mask.set_clipping_path(true);
            let (low_id, mid_id, high_id) = (low.id, mid.id, high.id);
            let children = [mask, low, mid, high].map(Arc::new).to_vec();
            let mut clip = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            if on_clip_group {
                clip.appearance.effects.push(effect.clone());
            }
            let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(clip)]);
            shaper.extras_mut().shaper = Some(Box::default());
            let unit = shaper.id;
            let mut outer = Node::group(d.alloc_id(), vec![Arc::new(shaper)]);
            if !on_clip_group {
                outer.appearance.effects.push(effect.clone());
            }
            let mut around = outer.clone();
            let layer = d.default_layer();
            d.insert(layer, usize::MAX, outer).unwrap();
            let parted = unit_contents(&mut d, unit, vec![(low_id, None), (mid_id, Some(vec![made])), (high_id, None)]);
            let mut found = vec![];
            for copy in parted.into_iter().filter(Node::clips) {
                let look = &copy.clipping_path().unwrap().appearance;
                let shown = (look.has_drawn_fill(), look.has_drawn_stroke());
                // The art of the copy with the effect around it.
                let art = if on_clip_group {
                    vectorcraft_render::effects::evaluate_container(None, &copy)
                } else {
                    *around.children_mut().unwrap() = vec![Arc::new(copy)];
                    vectorcraft_render::effects::evaluate_container(None, &around)
                };
                let mut region = None;
                art.unwrap().walk(&mut |n| {
                    if let Some(mask) = n.clipping_path() {
                        region = vectorcraft_render::effects::clip_outline(mask).map(|r| r.0.bounding_box().width().round());
                    }
                });
                found.push((shown, region));
            }
            assert_eq!(found, [((true, false), Some(80.0)), ((false, true), Some(80.0))], "on the clip group: {on_clip_group}");
        }
        registry::remove(id);
    }

    /// The hidden stroke of a clipping path with a plug-in effect still counts for its Warp that measures the
    /// strokes. A plug-in that is not installed leaves the path as it is.
    #[test]
    fn a_warp_beside_a_plug_in_effect_measures_the_stroke_that_a_copy_hides() {
        use kurbo::Shape as _;

        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 30.0);
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let [measured, plain] = [true, false].map(|strokes| {
            let mut mask = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), look.clone());
            mask.appearance.effects.push(effect("plugin.test.engine.notinstalled", json!({})));
            mask.appearance.effects.push(effect("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": strokes})));
            mask.set_clipping_path(true);
            mask
        });
        // How far the edges of the region are from those that the measured Warp gives the clipping path.
        let region = |n: &Node| vectorcraft_render::effects::clip_outline(n).unwrap().0.bounding_box();
        let want = region(&measured);
        let apart = |n: &Node| {
            let b = region(n);
            (b.x0 - want.x0).abs() + (b.y0 - want.y0).abs() + (b.x1 - want.x1).abs() + (b.y1 - want.y1).abs()
        };
        assert!(apart(&plain) > 0.1, "the stroke counts: {}", apart(&plain));
        for shown in SHOWN {
            let copy = mask_showing(&measured, shown, Around::default());
            assert!(apart(&copy) < 1e-6, "{shown:?}: {}", apart(&copy));
        }
        // The Warp does not measure a stroke without a paint. The plug-in is given it all the same, hidden.
        let mut unpainted = measured.clone();
        unpainted.appearance.stroke_mut().unwrap().paint = Paint::None;
        let strokes = [&measured, &unpainted].map(|mask| {
            let fill = mask_showing(mask, (true, false), Around::default()).clip_paint().fill.unwrap();
            fill.appearance.stroke().map(|s| (s.visible, s.measure_in_clip_fill))
        });
        assert_eq!(strokes, [Some((false, true)), Some((false, false))], "the stroke stays with the fill, measured when it paints");
    }

    /// The hidden stroke that a copy keeps for a Warp of the stroke, or of a group of clipping pieces, counts
    /// for the region only. For the fills, a plug-in effect of the path is given the stroke hidden and not
    /// measured, and one of the group is given no stroke, as in the clipping path.
    #[test]
    fn a_stroke_measured_for_the_region_stays_out_of_the_fills_under_a_plug_in_effect() {
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let plugin = || effect("plugin.test.engine.notinstalled", json!({}));
        let warp = || effect("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": true}));
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 6.0);
        let plain = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), look);
        let mut path = plain.clone();
        path.appearance.effects.push(plugin());
        path.appearance.items.iter_mut().find(|i| !i.is_fill()).unwrap().effects_mut().push(warp());
        path.set_clipping_path(true);
        let mut pieces = Node::group(NodeId(2), vec![Arc::new(plain)]);
        pieces.extras_mut().clip_pieces = true;
        pieces.appearance.effects.extend([plugin(), warp()]);
        // How many fills, strokes and strokes measured while hidden the paths in `n` have.
        let rows = |n: &Node| {
            let mut found = [0; 3];
            n.walk(&mut |n| {
                for item in &n.appearance.items {
                    match item {
                        AppearanceItem::Fill(_) => found[0] += 1,
                        AppearanceItem::Stroke(s) => {
                            found[1] += 1;
                            found[2] += usize::from(!s.visible && s.measure_in_clip_fill);
                        }
                    }
                }
            });
            found
        };
        for (what, mask, fills) in [("path", &path, [1, 1, 0]), ("pieces", &pieces, [1, 0, 0])] {
            assert_eq!(rows(&mask.clip_paint().fill.unwrap()), fills, "{what}: the clipping path");
            let copy = mask_showing(mask, (true, false), Around::default());
            assert_eq!(rows(&copy), [1, 1, 1], "{what}: the region measures the hidden stroke");
            assert_eq!(rows(&copy.clip_paint().fill.unwrap()), fills, "{what}: the copy");
        }
    }

    /// A geometry effect of the clip group, such as Outline Stroke, keeps the stroke that the lower copy hides.
    #[test]
    fn a_geometry_effect_of_a_clip_group_keeps_the_stroke_that_a_copy_hides() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 6.0);
        let mut mask = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
        mask.set_clipping_path(true);
        let plain = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(mask.clone())], clip: true });
        let mut outlined = plain.clone();
        outlined.appearance.effects.push(vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
        let strokes = [&plain, &outlined].map(|group| {
            let copy = mask_showing(&mask, (true, false), Around::default().and_on(group));
            copy.appearance.stroke().map(|s| (s.visible, s.width))
        });
        assert_eq!(strokes, [None, Some((false, 6.0))]);
    }

    /// The type path of clipping type, on its own or as a piece, paints with the fills and not again with
    /// the strokes.
    #[test]
    fn the_type_path_of_clipping_type_shows_with_its_fills() {
        use vectorcraft_doc::text::{CharStyle, TextKind, TextObject};

        let black = || Paint::solid(Color::BLACK);
        let style = CharStyle { fill: black(), stroke: black(), stroke_width: 1.0, ..Default::default() };
        let mut text = TextObject::point(Point::ORIGIN, "Ab", style);
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)) };
        text.type_path_paint = Some(Box::new(Appearance::basic(black(), Paint::None, 1.0)));
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let mut pieces = Node::group(NodeId(2), vec![Arc::new(text.clone())]);
        pieces.extras_mut().clip_pieces = true;
        for mask in [&text, &pieces] {
            for shown in SHOWN {
                let paint = mask_showing(mask, shown, Around::default()).clip_paint();
                let paints = (paint.background.is_some(), paint.fill.is_some(), paint.stroke.is_some());
                assert_eq!(paints, (shown.0, shown.0, shown.1), "{:?}", mask.id);
            }
        }
    }

    /// The members of a clip group in a Shaper group that stay are together in one copy of it, with the
    /// clipping path at its place. When something made comes between them, the copy below it has the
    /// clipping path's fill and the one above it its stroke.
    #[test]
    fn members_that_stay_keep_their_clip_group() {
        let black = || Paint::solid(Color::BLACK);
        let mut d = Document::new(400.0, 400.0);
        let mut path = |x: f64, fill: Paint| {
            let outline = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 200.0));
            Node::path(d.alloc_id(), outline, Appearance::basic(fill, black(), 1.0))
        };
        let [source, low, mid, high, made] = [0.0, 10.0, 20.0, 30.0, 40.0].map(|x| path(x, Paint::None));
        let mut mask = path(5.0, black());
        mask.set_clipping_path(true);
        let children = [&low, &mask, &mid, &high].map(|n| Arc::new(n.clone())).to_vec();
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(clip)]);
        shaper.extras_mut().shaper = Some(Box::default());
        let unit = shaper.id;
        let layer = d.default_layer();
        d.insert(layer, usize::MAX, shaper).unwrap();
        // The outlines in a copy of the clip group, and whether its clipping path has a fill and a stroke.
        let drawn = |n: &Node| {
            assert!(n.clips(), "{n:?}");
            let outlines: Vec<PathData> = n.children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
            let look = &n.clipping_path().unwrap().appearance;
            (outlines, n.clipping_path_index(), look.has_drawn_fill(), look.has_drawn_stroke())
        };
        let outlines = |members: &[&Node]| members.iter().filter_map(|n| n.path_data().cloned()).collect::<Vec<_>>();
        let mut contents = |mid_list: Vec<Node>| unit_contents(&mut d, unit, vec![(low.id, None), (mid.id, Some(mid_list)), (high.id, None)]);

        let one = contents(vec![]);
        assert_eq!(one.len(), 1);
        assert_eq!(drawn(&one[0]), (outlines(&[&low, &mask, &high]), Some(1), true, true));

        let parted = contents(vec![made.clone()]);
        assert_eq!(parted.len(), 3);
        assert_eq!(drawn(&parted[0]), (outlines(&[&low, &mask]), Some(1), true, false));
        assert_eq!(parted[1], made);
        assert_eq!(drawn(&parted[2]), (outlines(&[&mask, &high]), Some(0), false, true));

        // The member itself, with something made above it.
        let beside = contents(vec![mid.clone(), made.clone()]);
        assert_eq!(beside.len(), 3);
        assert_eq!(drawn(&beside[0]), (outlines(&[&low, &mask, &mid]), Some(1), true, false));
        assert_eq!(beside[1], made);
        assert_eq!(drawn(&beside[2]), (outlines(&[&mask, &high]), Some(0), false, true));
    }

    /// The members of a Shaper group that stay on both sides of something made are copied together: a
    /// connector above it is attached to the copy of the member below it.
    #[test]
    fn a_connector_that_stays_is_attached_to_the_members_that_stay() {
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};

        let mut d = Document::new(400.0, 400.0);
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let mut square = |x: f64| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look.clone());
        let [source, low, mid, high, made] = [0.0, 20.0, 40.0, 60.0, 80.0].map(&mut square);
        let across = craft_geom::Vec2::new(1.0, 0.0);
        let line = Route::Straight.path(Point::new(30.0, 5.0), Point::new(60.0, 5.0), across, -across);
        let mut wire = Node::path(d.alloc_id(), line, look);
        let end = |object: NodeId, port: Port| Some(Binding { object, port });
        wire.extras_mut().connector =
            Some(Connector { route: Route::Straight, start: end(low.id, Port::Right), end: end(high.id, Port::Left), keep_copied_route: false });
        let mid_id = mid.id;
        let originals = [low.id, high.id];
        let mut shaper = Node::group(d.alloc_id(), [source, low, mid, wire, high].map(Arc::new).to_vec());
        shaper.extras_mut().shaper = Some(Box::default());
        let unit = shaper.id;
        let layer = d.default_layer();
        d.insert(layer, usize::MAX, shaper).unwrap();

        let contents = unit_contents(&mut d, unit, vec![(mid_id, Some(vec![made.clone()]))]);
        let [low, between, wire, high] = contents.as_slice() else { panic!("three members and what was made: {contents:?}") };
        assert_eq!(*between, made);
        assert!(!originals.contains(&low.id) && !originals.contains(&high.id), "{:?} and {:?} are copies", low.id, high.id);
        let connector = wire.extras().connector.expect("a connector");
        assert_eq!([connector.start, connector.end], [end(low.id, Port::Right), end(high.id, Port::Left)]);
    }
}
