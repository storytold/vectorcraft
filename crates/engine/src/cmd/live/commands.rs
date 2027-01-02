use super::blend::{
    blend_create_spine, blend_expand, blend_info, blend_make, blend_options, blend_release, blend_replace_spine, blend_reverse_spine,
    blend_reverse_stack, blend_set_easing, can_replace_spine, can_reverse_spine, spine_add_anchor, spine_convert_anchor, spine_move_anchor,
    spine_remove_anchor, spine_reshape_segment,
};
use super::common::{has_blend, has_envelope, has_mesh};
use super::envelope::{
    env_edit_contents, env_expand, env_info, env_make_mesh, env_make_top, env_make_warp, env_options, env_release, env_reset_mesh, env_reset_warp,
    env_set_mesh_point,
};
use super::mesh::{mesh_add_line, mesh_create, mesh_delete_point, mesh_expand, mesh_move_point, mesh_move_points, mesh_set_color, mesh_slide_point};
use super::{CommandSpec, always, cmd, has_doc, has_multi, has_selection};
use crate::cmd::oncanvas::{keeping_turn, on_canvas};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        // ---------- Blend ----------
        cmd!(
            "object.blend.make",
            "Make…",
            ["Object", "Blend"],
            Some("Cmd+Alt+B"),
            "{ids?, steps?: n | distance?: pt | smooth?: bool, orientation?: page|path (default: the Blend Options set with nothing selected, else smooth colour and page), starts?: [anchor index | null, …] (per object of `ids`, else of the selection in paint order: the anchor the blend starts from, counted through the object's subpaths, a compound path's members and a group's paths in order, and an error past the last one, at an interior open anchor or for a member of a compound path; a closed subpath starts there, and an open path's last anchor runs it the other way. A start anchor makes rectangles blend anchor by anchor.), spacing?: smooth|steps|distance (with value), value?: n, easingType?: easeIn|easeOut|easeInOut|easeOutIn, ramp?: pct (0..100), colorShift?: pct (-100..100; 0: even), createSpine?: auto|always|never (default: the mode object.blend.createSpine sets; never: a blend without a spine, which takes no easing), rings?: bool (Fill to Stroke as Rings, as in object.blend.options; default: a blend among them keeps its own value, else the value set with nothing selected, else false), strokeEdges?: bool (Blend Stroke Edges, as in object.blend.options; default as for rings)} blend the selected objects (paint order) into a live blend; a blend among them takes the others in as more key objects (keeping its options, name, transparency and whether it has a spine) instead of nesting; run as a command it makes the blend at once, while the menu item and its shortcut open Blend Options first (a live preview; OK makes the blend and keeps its spacing and orientation for new blends); an object in `ids` that is hidden, locked or on a locked artboard is refused → {id}",
            has_doc,
            blend_make
        ),
        cmd!(
            "object.blend.release",
            "Release",
            ["Object", "Blend"],
            Some("Cmd+Alt+Shift+B"),
            "{} release the selected blends: the key objects come back and the spine (if the blend has one) stays as a path with no fill or stroke, below them; a blend with a name, opacity, blend mode, isolation, opacity mask or appearance of its own comes back as a group keeping them (and its knockout, except that Knockout Group is off where a visible 3D effect builds solids from the group, or where the blend has one and a visible geometry effect reshapes it) → {ids (the keys), spines: [ids], groups: [ids], warning? (keys lost text wrap options because wrapping text around them would take too much work)}",
            has_blend,
            blend_release
        ),
        cmd!(
            "object.blend.options",
            "Blend Options…",
            ["Object", "Blend"],
            None,
            "{id?: id, spacing?: smooth|steps|distance, value?: n, steps?: n, distance?: pt, orientation?: page|path, smooth?: bool, easingType?: easeIn|easeOut|easeInOut|easeOutIn, ramp?: pct, colorShift?: pct, rings?: bool, strokeEdges?: bool, starts?: [anchor index | null, …], defaults?: bool} set the options of the selected blends (or of the blend `id` alone; a hidden or locked one is an error); starts (needs `id`) gives, per key object of that blend in order, the anchor the blend starts from on it, counted as object.blend.make counts them, and null keeps that key's own (open paths require endpoints; more entries than keys, an interior open anchor, or an index past a key's last anchor is an error); easingType chooses the distribution, ramp sets its strength (0..100; 0 = even), colorShift (-100..100; 0 = even) shifts colours independently of shape/position easing, rings (Fill to Stroke as Rings, off by default) makes the steps between a closed key with only a fill and a closed key with only a stroke (solid or gradient paints other than contour gradients, no effects, no brush, dashes or width profile, and a stroke gradient placed like a fill's) draw no fill and an inside stroke whose weight goes from filling the step to the part of the stroke key's stroke inside its path, its color going from the fill's to the stroke's (not a boolean is an error), strokeEdges (Blend Stroke Edges, off by default) makes the steps between two closed paths or compound paths whose strokes have different alignments reach inside and outside the path by amounts that each go evenly from one key's to the other's, drawn as one or two strokes, instead of switching the alignment halfway (no effects on either key; both strokes painted, with no brush, no width profiles that give a step more than about 1,000 points, and no contour gradient or gradient along or across the path; not a boolean is an error) (each blend keeps its own value for every option omitted; out of range is an error and changes nothing; no undo step when nothing changes); with no blend selected and no `id`, or with `defaults: true` whatever is selected (an `id` with it is an error), the options new blends start with (spacing, orientation, rings and strokeEdges only; a tool setting, not an undo step) → {defaults?: true}",
            always,
            blend_options
        ),
        cmd!(
            "object.blend.createSpine",
            "Create Spine",
            [],
            None,
            "{mode?: auto|always|never} the Blend panel's Create Spine: whether new blends get a spine (auto and always: the straight lines between the key centers, as before; never: no spine to show, edit, reverse or release, and no easing, until Replace Spine gives one); with no `mode`, reads it; blends already made keep theirs (a tool setting kept with the preferences, not an undo step) → {mode}",
            always,
            blend_create_spine
        ),
        cmd!(
            "object.blend.setEasing",
            "Blend Easing",
            [],
            None,
            "{id? (default: the first selected blend), easingType?: easeIn|easeOut|easeInOut|easeOutIn, ramp?: pct (0..100), colorShift?: pct (-100..100)} set one blend's easing and color shift, as the blend widgets on the canvas do; omitted ones keep their value. easingType and ramp need a blend whose steps follow a spine (a replaced or edited spine, or Align to Path); a blend made without a spine takes them once Replace Spine has given it one; out of range, a hidden or locked blend and a blend with no spine are errors. A value that changes nothing records no undo step → {id, easingType, ramp, colorShift, changed}",
            has_doc,
            blend_set_easing
        ),
        cmd!(
            "object.blend.expand",
            "Expand",
            ["Object", "Blend"],
            None,
            "{} replace the selected blends by groups of their keys and steps, each keeping the blend's id, name, transparency (knockout and isolation included, except that Knockout Group is off where a visible 3D effect builds solids from the group, or where the blend has one and a visible geometry effect reshapes it), opacity mask and effects (a visible Pathfinder effect only where a 3D effect builds faces from it), but not its own fills and strokes, which the canvas does not draw, unless an effect such as Outline Stroke reads them to shape the faces of a 3D effect; a step of one subpath is a plain path, also between compound paths. Where the own fills and strokes of a group around a blend would paint other shapes, they become paths among its members first; where they can't (such as under an effect that reshapes the members), the blend stays, and the command fails when all of them do → {ids, leftLive?: [the blends that stay], warning? (blends stayed, or groups lost text wrap options because wrapping text around them would take too much work), warningDetails?: [the same warnings as separate strings]}",
            has_blend,
            blend_expand
        ),
        cmd!(
            "object.blend.replaceSpine",
            "Replace Spine",
            ["Object", "Blend"],
            None,
            "{} use the selected path as the spine of the selected blend (the path is consumed); a blend made without a spine gets this one; a path whose first subpath has no length, such as one of a single anchor, is an error and stays in the document",
            can_replace_spine,
            blend_replace_spine
        ),
        cmd!(
            "object.blend.reverseSpine",
            "Reverse Spine",
            ["Object", "Blend"],
            None,
            "{} reverse the order of the key objects along the spine; an error when a selected blend has no spine",
            can_reverse_spine,
            blend_reverse_spine
        ),
        cmd!(
            query "object.blend.info",
            "Blend Info",
            [],
            None,
            "{} the options of the first selected blend, else those new blends start with → {target: blend|defaults, id?, spacing: smooth|steps|distance, steps, distance, orientation: page|path, easingType?: easeIn|easeOut|easeInOut|easeOutIn, ramp?: pct, colorShift?: pct, rings: bool, strokeEdges: bool, keys?: [ids], starts?: [anchor|null], hasSpine?: false for a blend made without a spine (no `spine` then), spine?: {anchors: [{x, y, in: [x, y], out: [x, y]}], closed, keyAnchors: [anchor each key sits on] | null (keys spread evenly: a spine from Replace Spine), explicit: false for the straight lines between the key centres}}",
            always,
            blend_info
        ),
        cmd!(
            "object.blend.spine.moveAnchor",
            "Move Spine Point",
            [],
            None,
            "{id? (default: the selected blend), anchor: index, x, y, with?: [index…], handle?: in|out, independent?: bool, symmetric?: bool, link?: bool, proportional?: bool, at?: [x, y]} move a point of the blend's spine (its handles along), and the points `with` names by as much, or with `handle` place that handle's end at (x, y) (a smooth point keeps the other handle in line unless `independent`; `symmetric` mirrors the opposite handle about the anchor without changing its kind, except at an open end of the spine; `link` makes the point smooth with the other handle in line at its own length, a retracted one pulled out to the moved handle's length where a segment leaves the point on its side; `proportional` keeps the handle on its line, at the point nearest (x, y), and scales the other along its own by the same factor, as in path.setHandle (when a spine from Replace Spine first gets a point for a key inside the segment at a handle, that handle becomes shorter to keep the curve, and the factor, taken from the handle as displayed, applies to its new length); `symmetric`, `link` and `proportional` need `handle`, and no two of `independent`, `symmetric`, `link` and `proportional` can be true; all default false; `at`, with `handle` only, moves the point and both its handles there before the handle is placed). A key object sitting on a moved point moves with it. A segment whose two ends both move goes as a whole, with the points the edit puts on it for keys. The first edit turns the straight spine into a path",
            has_doc,
            spine_move_anchor
        ),
        cmd!(
            "object.blend.spine.convertAnchor",
            "Convert Anchor Point",
            [],
            None,
            "{id? (default: the selected blend), anchor: index, to: smooth|corner, x?, y?, at?: [x, y]} convert a blend spine point: dragging a corner creates symmetric smooth handles, clicking a point with handles retracts both. Without x/y, smooth uses the neighbouring spine points. `at` moves the point, its handles and a key object on it there before it is converted",
            has_doc,
            spine_convert_anchor
        ),
        cmd!(
            "object.blend.spine.reshapeSegment",
            "Reshape Spine Segment",
            [],
            None,
            "{id? (default: the selected blend), segment: index, t: 0..1, dx, dy, perpendicular?: bool, keepAngles?: bool (default: prefs reshapeKeepsHandleAngles), nearPointer?: bool (default: prefs reshapeBendsNearPointer)} bend a segment of the blend's spine so its point at t moves by (dx, dy), as path.reshapeSegment bends a path's (perpendicular, keepAngles and nearPointer too): a straight spine turns into a curve (#1111)",
            has_doc,
            spine_reshape_segment
        ),
        cmd!(
            "object.blend.spine.addAnchor",
            "Add Spine Point",
            [],
            None,
            "{id? (default: the selected blend), x, y} add a point to the blend's spine where it passes nearest (x, y) → {anchor}",
            has_doc,
            spine_add_anchor
        ),
        cmd!(
            "object.blend.spine.removeAnchor",
            "Delete Spine Point",
            [],
            None,
            "{id? (default: the selected blend), anchor: index} delete a point of the blend's spine that no key object sits on",
            has_doc,
            spine_remove_anchor
        ),
        cmd!(
            "object.blend.reverseFrontToBack",
            "Reverse Front to Back",
            ["Object", "Blend"],
            None,
            "{} reverse the stacking order of the selected blends",
            has_blend,
            blend_reverse_stack
        ),
        // ---------- Envelope ----------
        cmd!(
            "object.envelope.makeWithWarp",
            "Make with Warp…",
            ["Object", "Envelope Distort"],
            Some("Cmd+Alt+Shift+W"),
            "{ids?, style?: arc|arcLower|arcUpper|arch|bulge|shellLower|shellUpper|flag|wave|fish|rise|fisheye|inflate|squeeze|twist (arc), bend?: % -100..100 (50), h?: horizontal distortion % -100..100 (0), v?: vertical distortion % -100..100 (0), horizontal?: bool (true) | orientation?: horizontal|vertical, horizontalDistortion?: as h, verticalDistortion?: as v, version?: 0|1 (1: each style bends the bounds as one Bézier patch; 0: VectorCraft's earlier map)} envelope the selected objects with a warp (Envelope Options from object.envelope.options with nothing selected; type maps from its glyph outline bounds; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_selection,
            env_make_warp
        ),
        cmd!(
            "object.envelope.makeWithMesh",
            "Make with Mesh…",
            ["Object", "Envelope Distort"],
            Some("Cmd+Alt+M"),
            "{ids?, rows?: 1..50 (4), cols?: 1..50 (4), columns?: as cols} envelope the selected objects with a mesh of rows × cols patches over their bounds (type measured by its glyph outlines; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_selection,
            env_make_mesh
        ),
        cmd!(
            "object.envelope.makeWithTopObject",
            "Make with Top Object",
            ["Object", "Envelope Distort"],
            Some("Cmd+Alt+C"),
            "{ids?} the topmost selected path becomes the envelope of the others: its outline splits into four sides at its corners, and each piece of a side takes a share of the content in proportion to its control polygon's length, and a side whose pieces are all one curve split at anchors follows that curve's parameter (type maps from its glyph outline bounds; an object in `ids` that is hidden, locked or on a locked artboard is refused) → {id}",
            has_multi,
            env_make_top
        ),
        cmd!(
            "object.envelope.resetWithWarp",
            "Reset with Warp…",
            ["Object", "Envelope Distort"],
            None,
            "{style?, bend?, h?, v?, horizontal? | orientation? (as makeWithWarp; unset: the envelope's current warp, else arc 50 %), horizontalDistortion?: as h, verticalDistortion?: as v, version?: as makeWithWarp (unset: a warp envelope's own, else 1)} make the selected envelopes warp envelopes, keeping their content (no undo step when none changes)",
            has_envelope,
            env_reset_warp
        ),
        cmd!(
            "object.envelope.resetWithMesh",
            "Reset with Mesh…",
            ["Object", "Envelope Distort"],
            None,
            "{rows?: 1..50, cols?: 1..50 (unset: a mesh envelope's own, else 4), maintainShape?: bool (true: the mesh follows the current envelope shape, and a mesh that has these counts stays as it is; false: a flat grid over the content, type measured by its glyph outlines), columns?: as cols} make the selected envelopes mesh envelopes, keeping their content (no undo step when none changes)",
            has_envelope,
            env_reset_mesh
        ),
        cmd!(
            query "object.envelope.info",
            "Envelope Info",
            [],
            None,
            "{} the selected envelope's settings, or with none selected the defaults new envelopes get → {id: n|null, type: warp|mesh|topObject, style, bend, h, v, horizontal, version (a warp's map: 1, each style as one Bézier patch; 0, the earlier map), rows, cols, fidelity, antiAlias, preserveShape: clippingMask|transparency, distortAppearance, distortLinearGradients, distortPatternFills, boundsMargin?: [top, bottom, left, right] (shares of the content's height and width, a side shorter than 1e-6 pt taking the other side's, reported only when not zero: with distortAppearance, how far the box the content maps from reaches past its geometric bounds), boundsShift?: [top, bottom, left, right] (points along the envelope's own axes outwards, negative shares as in boundsMargin inwards, reported only when not zero: how far that box without the margins reaches past those bounds since a command replaced an object in the envelope by its art), keepStrokeWeight?: true (reported only when on), editing}",
            has_doc,
            env_info
        ),
        cmd!(
            "object.envelope.release",
            "Release",
            ["Object", "Envelope Distort"],
            None,
            "{} release the selected envelopes into their content and their shape (a grey gradient mesh for warp and mesh envelopes, the path for a top-object envelope; the content keeps the envelope's opacity, blend mode and opacity mask, and its effects on a group around the content with the envelope's id, whose Knockout Group is off with a visible 3D effect) → {ids, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_envelope,
            env_release
        ),
        cmd!(
            "object.envelope.options",
            "Envelope Options…",
            ["Object", "Envelope Distort"],
            None,
            "{fidelity?: 0..100, antiAlias?: bool, preserveShape?: clippingMask|transparency, distortAppearance?: bool, distortLinearGradients?: bool, distortPatternFills?: bool (the last two work with distortAppearance; the strokes and effects in a bent pattern's tiles scale with the pattern; on an envelope with boundsMargin, distortAppearance also switches the content between the box with the margins and its geometric box), keepStrokeWeight?: bool (needs distortAppearance and goes off with it: the strokes of paths paint along the distorted paths at their own weight instead of bending; an envelope opened from a file can have it on), style?, bend?, h?, v?, horizontal? (warp envelopes), horizontalDistortion?: as h, verticalDistortion?: as v, orientation?: horizontal|vertical, version?: 0|1 (warp envelopes' map, as makeWithWarp)} set the selected envelopes' options (no undo step when none changes); with no envelope selected, the options new envelopes get (see object.envelope.info)",
            has_doc,
            env_options
        ),
        cmd!(
            "object.envelope.expand",
            "Expand",
            ["Object", "Envelope Distort"],
            None,
            "{trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} replace the selected envelopes by groups of their distorted content (type outlined, symbol instances as their art, except in a clipping path, whether the envelope is in it or holds it, where an instance adds nothing to the region and stays an undistorted instance; in a clipping path, the art of placed documents clipped to their distorted frames, by which the path keeps clipping), keeping name, effects, opacity, blend mode, isolation, opacity mask and object attributes, with Knockout Group off with a visible 3D effect and where the envelope's setting would make the content knock itself out; the images, symbols, patterns, swatches, brushes, graph designs and composite fonts of placed documents in the envelope join the document, under free names where it has others of those names (a swatch it defines differently is not copied, and colors linked to it keep their color without the link; for the spot swatch of an embedded image's plate, the plate and those colors use a swatch with a numbered name instead); fails and changes nothing when those resources can't join, when placed documents in it contain each other or nest too deeply, when more than 256 nested placed documents need to be read, when neither the file nor the preview of a document placed directly in it can be read, when Distort Appearance needs the outline of a stroke that is too complex to outline, or when a geometry effect the distorted content replaces can't be applied in full (too complex, or its plug-in fails, is missing or is turned off). The own fills and strokes of a group or layer around an envelope whose group has other shapes (stroke outlines, the art of symbol instances) become paths among its members first; where they can't, the envelope stays, and the command fails when no other envelope is expanded → {ids, leftLive?: [the envelopes that stay for that], warning?: a stroke outline was too complex to trim, objects lost text wrap options because wrapping text around them would take too much work, or envelopes stayed for the paint of a group around them, warningDetails?: with envelopes left, the same warnings as separate strings}",
            has_envelope,
            env_expand
        ),
        cmd!(
            "object.envelope.editContents",
            "Edit Contents",
            ["Object", "Envelope Distort"],
            None,
            "{editing?: bool} toggle Edit Contents / Edit Envelope; leaving Edit Contents measures an envelope's boundsMargin again when the content's strokes reach differently than when Edit Contents began → {editing}",
            has_envelope,
            env_edit_contents
        ),
        cmd!(
            "object.envelope.setMeshPoint",
            "Move Envelope Mesh Point",
            [],
            None,
            "{id, index, x, y, handle?: 0 right|1 left|2 down|3 up, independent?: bool (default false)} move a point of a mesh or warp envelope (its handles follow), or with `handle` place that handle end at (x, y); on a top object envelope, an anchor of its outline (see object.mesh.movePoint); a warp's points are those of its grid (4×4 patches, or 8×8 or 16×16 where 4×4 draws more than 0.1% of its diagonal away from the warp), and its first edit makes it a mesh envelope on that grid in the same undo step (a warp no such grid follows is refused: Reset with Mesh first); object.mesh.movePoint, movePoints, addLine and deletePoint edit mesh and warp envelopes too; refused while the envelope's contents are edited",
            has_doc,
            env_set_mesh_point
        ),
        // ---------- Gradient mesh ----------
        cmd!(
            "object.mesh.create",
            "Create Gradient Mesh…",
            ["Object"],
            None,
            "{ids? (default: the selection; one that is hidden, locked or on a locked artboard is refused), rows?: n (4), cols?: n (4), appearance?: flat|center|edge, highlight?: % 0..100 (100), at?: [x,y], tolerance?: pt (0 or more; 0), columns?: as cols} convert paths and compound paths into gradient meshes using their fill paint (a color linked to a global or spot swatch: its points are linked to the swatch at the fill's tint; a gradient fill: the color it paints at each point), lightened per `appearance` (with `at`: 1×1 mesh plus lines through that point, or through the nearest point of the edge when `at` is outside within `tolerance`); an embedded image becomes a mesh over its rectangle (its transform kept) whose points take the average color and opacity of the picture around them (an image stored as CMYK keeps its ink amounts; in a CMYK document other images are separated through its color settings; a linked image is refused: embed it first); a path or compound path with more than one drawable subpath is refused (release it first). Target the whole compound path to convert it. An explicit ID for a compound path member is refused, including during Global Edit. Expand a Shaper group to convert its generated paths, including those wrapped in another group, or remove a source from the group to convert that source. Artwork inside a live dimension is refused. A closed one-anchor subpath counts when a round or projecting cap draws a visible dot. A dashed stroke draws a dot there only if its pattern places one there. If the pattern is invalid or too fine, the stroke draws solid. A solid stroke with a width profile draws no dot there. If the last nonempty subpath is closed, an inside-aligned dot counts only if it overlaps the fill area. An outside-aligned dot counts only if it extends past the fill area. The check uses document stroke width. The path stays unchanged if the overlap check reaches its work limit or dot visibility cannot be determined. A gradient fill's colors are sampled over the bounds of the path's segments, excluding lone anchors → {ids, index? (point in the last returned mesh when at is given), skipped?: [{id, reason}] (distorted or linked images, images with unreadable pixels or unusable geometry, compound path members, live Shaper artwork, artwork inside a live dimension, paths and compound paths with multiple drawable subpaths, an inconclusive dot check, or no usable outline, and eligible paths, compound paths, and images beyond the tolerance of `at`. Other object kinds are ignored), warning?: profile warnings and causes of requested skips and refused Global Edit peer conversions, each once, joined by \"; \", warningDetails?: the same warnings and reasons as separate strings}",
            has_selection,
            mesh_create
        ),
        cmd!(
            "object.mesh.setPointColor",
            "Set Mesh Point Color",
            [],
            None,
            "{id, index | points: [index…] | items: [{id, index | points}…], color? (#rrggbbaa and #rgba are refused), keepModel?: bool (as paint.setFill), swatch?: the name of a colour swatch to use instead of `color` (a global or spot one stays linked), tint?: % of a global or spot `swatch`, opacity?: 0..1} colour and/or opacity of gradient mesh points (one undo step; an index out of range changes nothing, and so does a call that changes no point, with no undo step)",
            has_doc,
            mesh_set_color
        ),
        cmd!(
            "object.mesh.movePoint",
            "Move Mesh Point",
            [],
            None,
            "{id, index, x, y, handle?: 0 right|1 left|2 down|3 up, independent?: bool (default false), drawn?: bool (false; true: as in path.moveAnchor)} move a point of a gradient mesh or a mesh or warp envelope (its handles follow; a warp becomes a mesh envelope, see object.envelope.setMeshPoint), or with `handle` place that handle end at (x, y). On a top object envelope, `index` numbers the anchors of its outline from 0, through its subpaths in order, and `handle` is 0 (to the next anchor) or 1 (to the one before), except on the straight closing segment of an open outline; a smooth anchor's other handle stays in line if present, unless `independent`, which makes the anchor a corner (a mesh's handles always are independent). The content follows the new outline, its corners stay on the anchors they were on if they lie on anchors and the same subpath stays the outline's largest one, and otherwise are found from the outline again, the envelope stays a top object envelope, and for a top object envelope a call that moves nothing records no undo step; refused while the envelope's contents are edited, and a top object envelope also while it is hidden or locked",
            has_doc,
            |s, p| on_canvas(s, p, "object.mesh.movePoint", mesh_move_point)
        ),
        cmd!(
            "object.mesh.slidePoint",
            "Slide Mesh Point",
            [],
            None,
            "{id, index, x, y, line: row|column, tolerance?: pt (0.1; 0.001..1), drawn?: bool (false; true: as in path.moveAnchor)} slide one interior point of a gradient mesh along its existing mesh line towards (x,y), refitting the adjacent curves without adding grid points; the line stays within tolerance in both directions, otherwise the edit is refused atomically; endpoints and envelopes are refused",
            has_doc,
            |s, p| on_canvas(s, p, "object.mesh.slidePoint", mesh_slide_point)
        ),
        cmd!(
            "object.mesh.movePoints",
            "Move Mesh Points",
            [],
            None,
            "{id, points: [index…] | items: [{id, index | points}…], dx, dy, drawn?: bool (false; true: (dx, dy) is a move on the canvas, as in path.moveAnchors)} move points of gradient meshes or mesh or warp envelopes by (dx, dy), their handles with them, and anchors of top object envelopes' outlines as object.mesh.movePoint moves one (warps become mesh envelopes, see object.envelope.setMeshPoint; one undo step; an index out of range changes nothing, and so does a call that moves no point, with no undo step); refused while an envelope's contents are edited",
            has_doc,
            mesh_move_points
        ),
        cmd!(
            "object.mesh.addLine",
            "Add Mesh Line",
            [],
            None,
            "{id, x, y, color? (#rrggbbaa and #rgba are refused), keepModel?: bool (as paint.setFill), swatch?, tint?: % (as object.mesh.setPointColor), tolerance?: pt (0 or more; 0)} add a row and a column through (x, y), inside or on the edge, to a gradient mesh (new point in `color` or `swatch`) or a mesh or warp envelope (a warp becomes a mesh envelope, see object.envelope.setMeshPoint); a point outside within `tolerance` of the edge adds them through the nearest point of the edge; at a point that is already a mesh point it adds no line, and records no undo step unless `color` or `swatch` changes a gradient mesh's point (an envelope's points have no color); refused while the envelope's contents are edited → {index}",
            has_doc,
            |s, p| keeping_turn(s, p, "object.mesh.addLine", mesh_add_line)
        ),
        cmd!(
            "object.mesh.deletePoint",
            "Delete Mesh Point",
            [],
            None,
            "{id, index} delete the mesh lines through a point of a gradient mesh or a mesh or warp envelope (a warp becomes a mesh envelope, see object.envelope.setMeshPoint), or an anchor of a top object envelope's outline (numbered as in object.mesh.movePoint), joining its neighbors; at least 3 anchors must be left in the outline's largest subpath, and another subpath left with one anchor is removed too; refused while the envelope's contents are edited",
            has_doc,
            |s, p| keeping_turn(s, p, "object.mesh.deletePoint", mesh_delete_point)
        ),
        cmd!(
            "object.mesh.expand",
            "Expand Gradient Mesh",
            ["Object"],
            None,
            "{} replace the selected meshes by groups of flat-colored pieces that keep the meshes' effects and other object attributes (perspective plane, text wrap). The pieces of an opaque mesh reach under their neighbors, unless the mesh or a group holding it wraps text or has a 3D effect that the mesh is not too large for (at most 4,096 pieces): then they meet without overlapping. The selected meshes and their Global Edit peers share a limit of 4,000,000 generated objects and must keep the document within the limits for reopening it (4,194,304 objects and 33,554,432 anchor points, or 524,288 and 4,194,304 in the web build). Exceeding a limit or encountering a damaged mesh refuses the entire edit. When area type below would take too much work to wrap around the pieces, the largest groups lose their text wrap options, as many as needed → {ids, warning?, warningDetails? (text wrap options were removed)}",
            has_mesh,
            mesh_expand
        ),
    ]
}
