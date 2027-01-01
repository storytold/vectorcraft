use super::anchors::{convert_anchor, curvature, curvature_edit, remove_anchor, remove_anchors, reshape_segment};
use super::cut::{erase_region, erase_segments, knife, split};
use super::freehand::{blob, freehand};
use super::quickpen::{quick_pen, quick_pen_length};
use super::smooth::{join_scrub, smooth_region};
use super::{CommandSpec, cmd, has_anchors, has_doc, has_selection};
use crate::cmd::oncanvas::{holding, on_canvas};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "path.freehand",
            "Pencil",
            [],
            None,
            "{points: [[x,y]…] or [[x,y,pressure]…] or [[x,y,pressure,tiltX,tiltY,rotation,wheel]…] (pen pressure 0..1: the stroke keeps it, for Calligraphic and Scatter brushes with Pressure variation; a point without one presses fully. Pen tilt in degrees, each −90..90, x positive leaning right and y leaning down the page, and barrel rotation in degrees clockwise, 0..360: the stroke keeps how far the pen leaned, which way and how far its barrel turned, for brushes with Tilt, Bearing and Rotation variation. An airbrush pen's finger wheel 0..1: the stroke keeps it for brushes with Stylus Wheel variation, a point without one half way; null for what a point lacks. A pressure, tilt, rotation or wheel outside its range, or a point array of more than seven numbers, is an error), fidelity?: pt (1.5; from 0.000015625 (0.01 / 640) to 100 / 0.0313 (about 3194.89), the Pencil's and the Paintbrush's 0.01 to 100 px Fidelity at the highest and the lowest zoom; a value outside that range is an error. The tools send their Fidelity in pixels divided by the zoom, kept within the range), fit?: bool (true; false: the points are joined by straight segments, as the Pencil previews a stroke with Live curve fitting off), closed?, style?: \"pencil\" (default) | \"brush\", fill?: bool, keepSelected?: bool (true: the drawn or continued path is selected; false: a new path leaves nothing selected, and a continued or redrawn one is deselected while the rest of the selection stays), preview?: bool (false; true: the stroke is drawn as a new path on top, as with Draw Normal, and the selection stays as it is, as the Pencil previews a stroke that redraws a path), extend?: {id, end?: \"end\" (default) | \"start\", subpath?: index (default: the last open subpath)}, connect?: {id, end: \"start\"|\"end\", subpath?: index (default: the last open subpath)} (only with extend), redraw?: {id, within?: pt (12)}, select?: bool = true (false keeps the selection from before the stroke, whatever keepSelected says), dot?: bool (false; true: one point drawn as a dot, a new open path of one zero-length segment at the point whose butt cap becomes round, without the dashes, width profile, arrowheads or named brush of the new-art appearance, as a Paintbrush click draws it with Paintbrush Tool Options › Paintbrush Click Draws a Dot on. It needs style \"brush\" and one point, and is an error with more points, with closed, preview, extend or redraw, and with a named brush)} fit a freehand stroke → {id}. extend continues the path from that end, and closes it when `closed` is true (left out, when the stroke ends within four Fidelities of the path's other end, 6 to 400 pt); with connect, the stroke ends on that end of another path's last open subpath, or of its `subpath`, and joins it on, in one path with the extended path's appearance (the other path is removed when nothing of it is left, and so is a compound path left empty); redraw (Edit Selected Paths) replaces the section of the path between where the stroke starts and ends, each within `within` of one subpath (the way round a closed one that leaves the bigger shape; on an open one the way the stroke runs along it at each end decides: it replaces the part it runs along where it starts and joins the part it runs into where it lands, so it replaces the part between, keeps it and closes the path along the stroke, or, when its ends disagree, ends where it is lifted; an end that leaves or meets the path squarely follows the other end, and when both do it closes only if it goes round both pieces beyond), the stroke's ends bent smoothly onto the path; a stroke that starts on it and returns to the same point adds a loop there, and one lifted farther than `within` from it takes the path with it: a closed subpath opens where the stroke starts, an open one is cut there and drops the part the stroke heads along, and the path ends where the stroke does. Any other style, extend end or connect end, connect without extend, a connect that names no other path with an open end, a connect that names a clipping path, or a path in a compound path or group that is one and that the extended path is not in, and a `subpath` that is not an open subpath of its path are errors, a stroke of one point without dot included, and nothing changes",
            has_doc,
            freehand
        ),
        cmd!(
            "path.curvature",
            "Curvature",
            [],
            None,
            "{points: [{x, y, corner?}], closed?, id?, drawn?: bool (false; true with id: the points are where the canvas shows them, in a blend key that the blend turns too), cornerToggled?: bool (false; true with id: a point became a corner or a smooth point, which is an undo step also when the curve stays the same, as with two points, unless it runs in a batch, script or preview)} create (or with id: replace) a path curving through the points → {id}",
            has_doc,
            curvature
        ),
        cmd!(
            "path.curvatureEdit",
            "Curvature",
            [],
            None,
            "{id, subpath?, op: \"move\"|\"insert\"|\"extend\"|\"close\", anchor?, segment?, t?, end?: \"start\"|\"end\", from?: \"keep\"|\"smooth\"|\"corner\", corner?, reflow?, x?, y?, drawn?: bool (false; true: as in path.moveAnchor)} edit a path with the Curvature tool, making the edited anchor direct-selected → {anchor}. move: anchor to x, y, re-curving its two segments. With reflow: true, also update the tangents of the adjacent smooth anchors on a path. The Curvature tool uses reflow when dragging an existing path point; an edit to a live shape uses the local move. insert: a smooth anchor at t on segment, the shape unchanged (with x, y: then moved there); extend: an open subpath goes on from its end (default) or start to a new end at x, y, curving into it unless corner is true; close: an open subpath closes from that end. The old end bends into the new segment as from says: keep its curve (default), smooth through its neighbours, or a corner",
            has_doc,
            |s, p| on_canvas(s, p, "path.curvatureEdit", curvature_edit)
        ),
        cmd!(
            "path.quickPen",
            "Quick Pen",
            [],
            None,
            "{start?: [x, y] (a new path starts there), id? (or: draw on this path), subpath?: index (0), keep?: count (default: all its points; the points after the first `keep` are replaced), pieces?: [{x, y, action?: \"line\" (default)|\"continuousArc\"|\"sharpArc\", turn?: 1..359 degrees (180), flip?: bool}] (at most 10000), closed?: bool, connect?: {id, subpath?: index (0), end: \"start\"|\"end\"} (only with id, and not with closed), drawn?: bool (false; true with id: the pieces' x and y are where the canvas shows the path, as in path.moveAnchor)} draw a path of straight lines and circular arcs as the Quick Pen tool does, each piece from the path's last point to x, y: a line; a continuous arc, which leaves its start in the direction the path arrives in (with no direction, the first piece of a path, it is drawn as a sharp-corner arc; with its end straight ahead or straight behind, as a line); a sharp-corner arc, which turns through `turn` degrees and bulges to the left of the direction drawn (with flip, to the right). A piece that ends where the path does adds nothing. closed: a last piece that ends on the first point joins it, otherwise a straight segment closes the path. connect: after the pieces, the path is joined to that end of another open subpath, in the same path or another one: a last piece that ends on it becomes one anchor with it, otherwise a straight segment joins the two; the path drawn on keeps its id and look, and the other path is removed when nothing of it is left. A new path takes the current paint (a black stroke when it has neither fill nor stroke); the path is selected, as one undo step → {id}. Without id, `start` must be given; with id, the subpath must be open and `start` is refused",
            has_doc,
            |s, p| on_canvas(s, p, "path.quickPen", quick_pen)
        ),
        cmd!(
            "path.quickPenLength",
            "Quick Pen",
            [],
            None,
            "{id, subpath?: index (0), end?: \"end\" (default)|\"start\", length: pt, drawn?: bool (false; true: a key that a blend turns keeps its turn, so the other points stay where the canvas shows them)} make the line or arc at that end of the open subpath `length` long, as dragging the Quick Pen tool's length handle does: a line keeps its other point and its direction; an arc (the segments before the end that lie on one circle and turn the same way) keeps its other point, its circle and the way it turns, with a sweep of at most 359°. length runs from 0.001 to 1000000 pt for a line, and to 359° of the circle for an arc. A length the piece already has changes nothing; otherwise the path is selected, as one undo step → {id, kind: \"line\"|\"arc\", length}. An end that is neither straight nor a circular arc, a closed subpath, a locked or hidden path, a length outside the range and a result that would reach past the canvas are errors",
            has_doc,
            |s, p| on_canvas(s, p, "path.quickPenLength", quick_pen_length)
        ),
        cmd!(
            "path.removeAnchor",
            "Delete Anchor Point",
            [],
            None,
            "{id (a path, or type on a path), subpath?, anchor, curvature?, with?: [{id, anchors: [[subpath, anchor], ...]}, ...] (anchors of paths that are removed too in the same undo step, each once, as the Shared Points tool sends; a locked or hidden path is refused)} remove one anchor, re-fitting the curve (with curvature: true, the curve where it was follows the remaining anchors, as the Curvature tool curves its points) → {removedObject} (whether the path `id` went with its last anchors); type on a path keeps two anchors on its path at least; on a path with rounded Live Corners, the corner the anchor belongs to is removed and the other corners stay live",
            has_doc,
            remove_anchor
        ),
        cmd!(
            "path.removeAnchors",
            "Remove Anchor Points",
            ["Object", "Path"],
            None,
            "{} remove the direct-selected anchors without opening their paths, refitting the curve round each; the anchor after each removed one is selected, so running it again goes on along the path; on a path with rounded Live Corners, the corners the anchors belong to are removed and the other corners stay live → {removedObjects}",
            has_anchors,
            |s, p| {
                let ids: Vec<_> = s.doc()?.selection.anchors.keys().copied().collect();
                holding(s, ids, |s| remove_anchors(s, p))
            }
        ),
        cmd!(
            "path.convertAnchor",
            "Convert Anchor Point",
            [],
            None,
            "{id (a path, or type on a path), subpath?, anchor, to: \"corner\"|\"smooth\", x?, y?, at?: [x,y], drawn?: bool (false; true: as in path.moveAnchor)} (smooth with x/y: out handle there, in handle mirrored; without: as the Curvature tool curves a point, along the circle through it and its neighbours, or at an open end one handle into the curve; at moves the anchor and both handles there before it is converted)",
            has_doc,
            |s, p| on_canvas(s, p, "path.convertAnchor", convert_anchor)
        ),
        cmd!(
            "path.reshapeSegment",
            "Reshape Segment",
            [],
            None,
            "{id (a path, or type on a path), subpath?, segment, t: 0..1 (0.5; within 0.05 of an end counts as 0.05 from it), dx, dy, perpendicular?: bool, keepAngles?: bool (Keep Handle Angles: both handles keep their directions and only change length; default: prefs reshapeKeepsHandleAngles), nearPointer?: bool (the handle nearer the point at t moves more, instead of both alike; keepAngles wins over it; default: prefs reshapeBendsNearPointer), with?: [{id, subpath?, segment, reversed?: bool (false; true: that segment runs the other way, so it bends at 1 - t)}, ...] (other segments bent the same way in the same undo step, as the Shared Points tool sends; with keepAngles, a nearly coincident segment follows the main segment's handle motion and its handles can turn slightly to keep the edges close; one listed twice, or the segment itself, bends once; when the bend turns a handle at a smooth end, a handle of another bent segment's path that ended with it follows), follow?: [{id, anchors: [[subpath, anchor], ...], onEdges?: [[subpath, anchor, edgeId, edgeSubpath, segment], ...]}, ...] (anchors of other paths at the segment's ends: each handle that ended where a bent or turned one did, or ended near it on a nearly coincident edge, takes its new end, and a smooth anchor turns its other handle; onEdges as in path.setHandle; a locked or hidden path is refused), drawn?: bool (false; true: (dx, dy) is a move on the canvas, as in path.moveAnchors)} bend a segment so the point at t moves by (dx, dy); with perpendicular (Shift, which wins over keepAngles), both handles stand at right angles to the line between its anchors at one length, and the point at t lies as far from that line as the moved point does; with keepAngles, the point lands within a fraction of a percent of the drag (handles that are nearly parallel let it lag across them instead of growing without bound), and a straight segment bends as without it, as it does with nearPointer",
            has_doc,
            reshape_segment
        ),
        cmd!(
            "path.split",
            "Split Path",
            [],
            None,
            "{id, subpath?, segment, t: 0–1 (0.5), cutWidthProfile?: bool (false)} or {id, subpath?, anchor, cutWidthProfile?: bool (false)}: closed paths open there, open paths become two (a clipping path or a key of a blend stays one path of two subpaths); one of the two new end points is left selected; the paths keep the source's fill and stroke settings except that every stroke's alignment becomes Center (in a path of several subpaths, the other subpaths' strokes too); with cutWidthProfile: true on a single-subpath path that owns its stroke (the Scissors tool with Alt+Shift when enabled), open paths split their variable-width profile between the two pieces and closed paths rotate their profile (resetting profile_start to 0) so widths stay in place (an open path that stays one path keeps its whole profile on each piece, as a path of several subpaths does) → {ids}. A t outside 0–1 is refused with an error, and nothing changes",
            has_doc,
            split
        ),
        cmd!(
            "path.knife",
            "Knife",
            [],
            None,
            "{points: [[x,y]…] (pen values after x and y are checked as path.freehand checks them and do not change the cut), fidelity?: pt (optional, from 0.000015625 to about 3195)} cut closed shapes (selected, or all when nothing is selected; in isolation mode only those in the isolated object) along the polyline → {ids}. The pieces share the cut edge, so no gap is left between them. A cut that splits off no piece changes nothing. In an isolated member of a compound path, the pieces that meet in a hole another member makes stay joined. Art that cannot be cut, such as art with too many segments, stays as it is with a `warning`, and is an error when nothing else was cut. The Knife's freehand drag sends one screen pixel as its fit tolerance. A fitted cut is used for the whole object when it reduces its anchor count and keeps the number of pieces and the number of contours per piece. An invalid fidelity is refused and changes nothing.",
            has_doc,
            knife
        ),
        cmd!(
            "path.eraseRegion",
            "Eraser",
            [],
            None,
            "{points: [[x,y]…] or [[x,y,pressure]…] or [[x,y,pressure,tiltX,tiltY,rotation]…] or [[x,y,pressure,tiltX,tiltY,rotation,wheel]…] (pen pressure 0..1, tilt −90..90°, barrel rotation 0..360° clockwise, finger wheel 0..1; pen values are checked as path.freehand checks them), size?: pt (10; from 0.1 to 1000), angle?: ° (0, −180–180: the tip's long axis counter-clockwise from level), roundness?: % (100, 1–100), angleMode?, roundnessMode?, sizeMode?: \"fixed\" (default) | \"random\" | \"pressure\" | \"tilt\" | \"bearing\" | \"rotation\" | \"stylusWheel\" (Eraser Tool Options' variation menus; a varied angle turns either way, clockwise or counter-clockwise), angleVariation?: ° (0–180, default 0, either way: clockwise or counter-clockwise), roundnessVariation?: % (0–100, default 0), sizeVariation?: pt (0–1000, default 0), fidelity?: pt (optional, from 0.000015625 to about 3195; the Eraser requests one screen pixel as its fit tolerance)} or {rect: [x, y, width, height] (pt; the Eraser's Alt-drag marquee)} erase the stroke of an elliptical tip from paths (selected, or all; in isolation mode only those in the isolated object) → {ids}. The tip is `size` across its long axis, which runs at `angle` counter-clockwise from horizontal; its short axis is `roundness` percent of the long one. A value whose mode is not fixed varies by up to its variation either way: random draws one value for the drag; pressure goes from the value less the variation where the pen presses lightest to the value plus it where it presses hardest (size on pressure as path.blob); tilt from less with the pen lying flat to more with it upright; bearing and rotation from less at −180° to more at 180° of the pen's lean direction or barrel turn; stylusWheel from less at one end of an airbrush pen's finger wheel travel to more at the other. A drag without that pen reading (a mouse) erases at the value itself. An angle or roundness outside its range, an unknown mode, or a variation below 0 or past its range is refused with an error and erases nothing. So is a path that the tip or the rectangle reaches and that crosses itself too often to combine. `rect` in place of `points` erases everything inside the rectangle: closed paths and filled open paths (not one whose fill Don't Fill Open Paths hides, which counts as unfilled) lose its area (a cut open path with a painted stroke stays open along the longest straight run of an implicit closing edge unless an explicit segment overlaps that edge; other closing runs take the stroke), except a member of a compound path with a painted stroke, a path in a group or layer with a painted stroke, and a stroked path with any subpath enclosing no area or with a canceling combined fill; those and other open paths are cut where they cross its edges (with Don't Fill Open Paths on, a path of open and closed subpaths loses area in its closed ones, and its open ones are cut, as are its stroked closed ones that enclose no area); the tip's size, angle, roundness and variations do not apply. A width or height of 0 or less, a value that is not a finite number, or `points` and `rect` together is an error. `fidelity` with `rect` is an error unless it is null; tool.setOption for the Eraser does not take `fidelity`. With `fidelity`, a drag of 3 to 1,024 points with a fixed tip cuts filled areas and open outlines along a smooth path when that leaves less than half the anchors in the swept area. The fit tolerance is capped at a quarter of the tip's short axis. A mode other than fixed counts as fixed when its variation is 0. The smooth swept area must have as many separate outlines (its edge and its holes) as the swept area of the points, and the smooth path is checked to lie within 1.5 times that tolerance of the drag. An outline no larger than the square of the fidelity in effect, such as a pinhole at a tight turn, does not count, and the smooth cut erases it with the rest. The budget is 65,536 points checked along each smooth path tried, with each point compared with the drag's steps, up to 1,023 steps. The straight-step fit gets a fresh budget if the curved fit fails. A path that needs more points checked is rejected. Otherwise, or with fidelity left out, the cut runs along the points as given. Narrow tips keep their cut width in fill and outline cuts. When nothing is erased, no undo step is added",
            has_doc,
            erase_region
        ),
        cmd!(
            "path.eraseSegments",
            "Path Eraser",
            [],
            None,
            "{points: [[x,y]…] (pen values after x and y are checked as path.freehand checks them and do not change what is erased), width?: pt (8; from 0.001 to 1000)} erase the parts of selected paths under the drag → {ids}. A width outside 0.001 to 1000 is refused with an error, and nothing changes",
            has_selection,
            erase_segments
        ),
        cmd!(
            "path.smoothRegion",
            "Smooth",
            [],
            None,
            "{points: [[x,y]…] (pen values after x and y are checked as path.freehand checks them and do not change the smoothing), radius?: pt (12; from 0.001 to 1000), fidelity?: pt (2.5; from 0.000078125 to about 3195, the Smooth tool's 0.05 to 100 px at the highest and the lowest zoom: the tool sends its Fidelity in screen pixels divided by the zoom, kept within the range), smoothness?: % (50; 0 to 100: how far along the path each point is averaged before the refit, in proportion: none at 0, twice as far as at 50 at 100)} smooth selected paths near the drag, keeping a corner where the path turns by more than 57.5° at the anchor and over radius and twice radius on either side, and leaving a subpath as it is when the result would not be smoother (docs/mcp.md) → {ids, before, after}. A radius, fidelity or smoothness outside its range is refused with an error, and nothing changes",
            has_selection,
            smooth_region
        ),
        cmd!(
            "path.joinScrub",
            "Join",
            [],
            None,
            "{points: [[x,y]…] (pen values after x and y are checked as path.freehand checks them and do not change the join), tolerance?: pt (12; from 0.001 to 1000)} trim two crossing open paths whose overhanging ends are scrubbed and join them at the crossing, or without such a crossing join the open-path endpoints scrubbed over → {id}, null when nothing is joined. With more than 64 open subpaths among the paths it works on, it looks for no crossing and only joins endpoints. A clipping path is not joined on to a path outside it. A tolerance outside 0.001 to 1000 is refused with an error, and nothing changes",
            has_doc,
            join_scrub
        ),
        cmd!(
            "path.blob",
            "Blob Brush",
            [],
            None,
            "{points: [[x,y]…] or [[x,y,pressure]…] or [[x,y,pressure,tiltX,tiltY,rotation,wheel]…] (pen pressure 0..1, tilt −90..90°, barrel rotation 0..360° clockwise, finger wheel 0..1; pen values are checked as path.freehand checks them), size?: pt (10; from 0.1 to 1000), angle?: ° (0, −180–180: the tip's long axis counter-clockwise from horizontal, on the page), roundness?: % (100, 0–100: the tip's short axis in percent of its long one, 100 round; 0 is drawn as 0.1), angleMode?, roundnessMode?, sizeMode?: \"fixed\" (default) | \"random\" | \"pressure\" | \"tilt\" | \"bearing\" | \"rotation\" | \"stylusWheel\" (Blob Brush Tool Options' variation menus: the value varies by up to its variation either way, as path.eraseRegion reads the modes, and a varied angle turns either way, clockwise or counter-clockwise; random draws one value for the stroke, the same one whenever the same points are painted; with the others the tip at each point of the stroke takes what the pen read there; the roundness stays within 0–100% and the size at 0.1 pt or more; a stroke without that reading keeps the value), angleVariation?: ° (0; from 0 to 180, either way: clockwise or counter-clockwise), roundnessVariation?: % (0; from 0 to 100), sizeVariation?: pt (0; from 0 to 1000) (each checked with Fixed too), fidelity?: pt (0.01–100; the brush follows the stroke fitted at this tolerance as path.freehand fits a Pencil stroke, and a higher value gives a smoother shape; without it the brush follows every point), merge?: true, mergeOnlySelection?: bool (false: merge with any touching same-color blob; true: only with selected ones), keepSelected?: bool (false: the drawn or merged path is not selected, and the rest of the selection stays; true: it is selected), select?: bool = true (false keeps the selection from before the stroke, whatever keepSelected says, without the blobs it merged)} filled brush shape, merged with the topmost touching same-color blob and the touching ones next to it in stacking order in its group or layer (in isolation mode only those in the isolated object) → {id}. An unknown mode, a size, angle, roundness, variation or fidelity outside its range, or a path to merge with that crosses itself too often to combine, is rejected with an error, and nothing changes. A merge retains the width of a narrow brush tip",
            has_doc,
            blob
        ),
    ]
}
