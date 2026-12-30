//! Creating art: shapes, paths, text.

use std::borrow::Cow;

use craft_geom::curvature::{self, NoCircle};
use craft_geom::{Affine, Anchor, AnchorKind, FillRule, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{drawn_object, drawn_transform};
use vectorcraft_doc::{Appearance, CharStyle, Document, LiveShape, Node, NodeKind, Selection, TextObject};
use vectorcraft_tools::addons::box3d::CustomShape;
pub use vectorcraft_tools::draw2::ease_arc_ends;

use super::newart::NewArt;
use super::oncanvas::{CanvasArt, drawing_into};
use super::{
    CommandSpec, NodeId, Result, Session, bad, bool_or, check_numbers, check_switches, cmd, color_value, f64_or, f64_req, finite_numbers, has_doc,
    index_opt, number_or, object_param, str_param, switch_or,
};
use crate::EngineError;

/// Runs drawing command `cmd` with the new art going on the layer `onLayer` names, or on top of the
/// contents of the layer or group `parent` names ([`art_parent`]), or in the compound path or group
/// `memberOf` names ([`member_layer`], [`Placing`]), in the Normal drawing mode and whatever is
/// isolated or being edited. Without any of these keys the command draws as it does by itself.
pub(crate) fn on_layer(s: &mut Session, p: &Value, cmd: &str, run: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    let named = match object_param(p, "memberOf", cmd)? {
        Some(_) if p.get("parent").is_some() || p.get("onLayer").is_some() => {
            return Err(bad(cmd, "give `memberOf` without `parent` and `onLayer`"));
        }
        Some(container) => Some(member_layer(&s.doc()?.doc, container, cmd)?),
        None => art_parent(s, p, cmd)?,
    };
    // A null `onLayer` draws normally on the active layer, as the params text says.
    let parent = match p.get("onLayer") {
        Some(_) if named.is_some() => return Err(bad(cmd, "give `parent` or `onLayer`, not both")),
        None if named.is_none() => return run(s),
        None => named,
        Some(Value::Null) => None,
        Some(_) => {
            let layer = object_param(p, "onLayer", cmd)?;
            let d = &s.doc()?.doc;
            if !layer.is_some_and(|id| d.node(id).is_some_and(|n| n.is_layer() && d.is_editable(id))) {
                return Err(bad(cmd, "onLayer must name an editable layer"));
            }
            layer
        }
    };
    let mode = std::mem::replace(&mut s.draw_mode, crate::DrawMode::Normal);
    let isolation = std::mem::replace(&mut s.doc_mut()?.isolation, parent);
    let result = run(s);
    s.doc_mut()?.isolation = isolation;
    s.draw_mode = mode;
    result
}

fn subpaths_changed(before: &Document, after: &Document, id: NodeId) -> bool {
    let before = before.node(id).and_then(Node::path_data).map(|path| &path.subpaths);
    let after = after.node(id).and_then(Node::path_data).map(|path| &path.subpaths);
    match (before, after) {
        (Some(before), Some(after)) => !std::ptr::eq(before, after) && before != after,
        _ => before.is_some() != after.is_some(),
    }
}

/// Drop direct selections whose indices may refer to different points after drawing.
pub(crate) fn drop_reshaped_picks(before: &mut Selection, doc_before: &Document, doc_after: &Document) {
    let key_path = before.key_anchor.map(|(id, _)| id).filter(|id| !before.anchors.contains_key(id));
    let reshaped: Vec<NodeId> = before.anchors.keys().copied().chain(key_path).filter(|id| subpaths_changed(doc_before, doc_after, *id)).collect();
    for id in reshaped {
        before.anchors.remove(&id);
        before.segments.remove(&id);
        if before.key_anchor.is_some_and(|(path, _)| path == id) {
            before.key_anchor = None;
        }
    }
}

/// Runs drawing command `cmd` ([`crate::DRAWS_NEW_ART`]). With `select: false` the selection from
/// before the command comes back once it has drawn, in the same undo step, so what it drew is left
/// unselected; a `select` that is not true or false is an error, and nothing is drawn. The current
/// layer stays the one the command drew on. Objects the command removed (blobs it merged) leave the
/// selection, and a path whose geometry the command changed (a stroke that extended or redrew it)
/// comes back selected whole rather than by anchor numbers that may no longer match.
pub(crate) fn unselected_if_asked(s: &mut Session, p: &Value, cmd: &str, run: impl FnOnce(&mut Session) -> Result<Value>) -> Result<Value> {
    if switch_or(p, "select", true, cmd)? {
        return run(s);
    }
    let (uid, mut before, doc_before) = {
        let st = s.doc()?;
        (st.uid, st.selection.clone(), st.doc.clone())
    };
    let appearance_item = s.active_appearance_item.clone();
    let result = run(s)?;
    let menu = s.menu.clone();
    let st = s.document_mut(uid).ok_or(EngineError::NoDocument)?;
    drop_reshaped_picks(&mut before, &doc_before, &st.doc);
    let (objects, new_art) = (before.objects.clone(), before.new_art.clone());
    before.prune(&st.doc);
    crate::deselect_hidden(&menu, &st.doc, &mut before);
    let made = std::mem::replace(&mut st.selection, before);
    st.protect_locked_artboards(&objects, &new_art, None);
    st.filter_restored_selection();
    if st.selection != made {
        st.selection_record = None;
        st.revision += 1;
        st.selections = st.selections.wrapping_add(1);
    }
    s.active_appearance_item = appearance_item;
    Ok(result)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "shape.rectangle",
            "Rectangle",
            [],
            None,
            "{x, y, width, height, onLayer?: layer id|null (draw normally on this layer), parent?: id (instead of onLayer: a shown, unlocked layer or group, and the shape goes on top of its contents, whatever the drawing mode; refused: the groups text.create's parent refuses), memberOf?: id (instead of onLayer and parent: a shown, unlocked compound path, compound shape or group, and the shape becomes a path on top of its contents in the same step, with the paint and pixel alignment node.move gives one there; a group on a locked artboard is taken and a compound path on one refused, as node.move does; refused: the other groups parent refuses), radius?: pt (0 or more), rotation?: deg clockwise about the centre (0: upright), align?: bool = true (false ignores Align New Objects to Pixel Grid), reversed?: bool = false (true: a plain path that runs the other way, as path.reverse makes it), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            rectangle
        ),
        cmd!(
            "shape.ellipse",
            "Ellipse",
            [],
            None,
            "{x, y, width, height, onLayer?: layer id|null (draw normally on this layer), parent?: id (as shape.rectangle), memberOf?: id (as shape.rectangle), reversed?: bool = false (as shape.rectangle), rotation?: deg clockwise about the centre (0: upright), anchors=4 (2–1000: smooth anchors spaced evenly by angle; a count other than 4 follows `live`), live?: bool (default: true with 4 anchors, else prefs keepEllipseAnchorsLive, off by default; true draws a live ellipse, whose pie angles object.setLiveShape changes, false a plain path), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            ellipse
        ),
        cmd!(
            "shape.polygon",
            "Polygon",
            [],
            None,
            "{cx, cy, radius? (required unless edgeLength is given), edgeLength?: positive pt between adjacent corners (sets size instead of radius), onLayer?: layer id|null (draw normally on this layer), parent?: id (as shape.rectangle), memberOf?: id (as shape.rectangle), reversed?: bool = false (as shape.rectangle), sides=6 (3..1000), rotation?: deg clockwise (0: a corner straight up), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            polygon
        ),
        cmd!(
            "shape.star",
            "Star",
            [],
            None,
            "{cx, cy, radius1? (required unless edgeLength is given), radius2?: pt (default: half radius1), edgeLength?: positive pt between adjacent anchors (scales both radii proportionally; with no radii, inner:outer is 1:2), onLayer?: layer id|null (draw normally on this layer), parent?: id (as shape.rectangle), memberOf?: id (as shape.rectangle), reversed?: bool = false (as shape.rectangle), points=5 (2..1000), rotation?: deg clockwise (0: a point straight up), select?: bool = true (false keeps the prior selection)} → {id}: a live star (a plain path when reversed or in a compound path) whose points and ratio object.setLiveShape changes",
            has_doc,
            star
        ),
        cmd!(
            "shape.drawTrail",
            "Draw Shape Trail",
            [],
            None,
            "{label?, commands: [{command, params}]} draw a trail of basic shapes as one edit, retaining the opening selection (Rectangle, Ellipse, Polygon, Star or Line Segment commands; at most 129 steps). Parameter preflight checks each shape, including when the trail is a batch step. Draw Behind uses the normal stacking order while drawing each shape → {results: [each shape command's result]}",
            has_doc,
            super::fileio::draw_shape_trail
        ),
        cmd!(
            "shape.flare",
            "Flare",
            [],
            None,
            "{cx, cy, diameter=100 (1 or more), opacity=50 (% 0..100), brightness=30 (% 0..100), growth=20 (% 0..1000), fuzziness=50 (% 0..100), rays=15 (0..50), longest=300 (% 0..1000), rayFuzziness=100 (% 0..100; a setting outside its range is an error), rotation=0 (deg, turns the rays clockwise; the bounding box turns with them only at the negative of prefs constrainAngle), x2?, y2? (ring end, both or neither: one alone is an error; else pathLength at direction), pathLength=300, rings=10 (0..50), largest=50 (% 0..1000), direction=45 (deg counter-clockwise from 3 o'clock: where the rings run from the centre), seed?, ringSeed? (whole number below 2^53: deterministically places every ring along the path, including the first for small seed values, keeping their count and sizes), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            super::flare::flare
        ),
        cmd!(
            "shape.editFlare",
            "Edit Flare",
            [],
            None,
            "{ids?|id?: flares (default: the selected flares), cx?, cy? (the center, where it is drawn now), x2?, y2? (the rings' end point, where it is drawn now; else pathLength at direction from the center, both where it is drawn now, when either is given; else where it was), diameter?, opacity?, brightness?, growth?, fuzziness?, rays?, longest?, rayFuzziness?, rotation? (deg, turns the rays clockwise; the bounding box keeps its angle), pathLength?, rings?, largest?, direction? (as shape.flare, with the same ranges: what is left out stays as it was)} draws each flare again in its place, moved, scaled, rotated, reflected or sheared as it has been since it was drawn, as one undo step (none when nothing changes); a flare whose parts were edited, or that is locked or hidden, is not one → {ids}",
            has_doc,
            super::flare::edit_flare
        ),
        cmd!(
            "shape.circleThroughPoints",
            "Circle Through Points",
            [],
            None,
            "{points?: [[x, y], [x, y]] or [[x, y], [x, y], [x, y]] (two: the ends of a diameter; left out: the two or three selected anchor points, where a path selected whole counts all its anchors and selected segments' ends do not count), center?: [x, y] (the circle's center; `points` then holds the one point its edge passes through, [[x, y]]), diameter?: length (the circle of that diameter from the one point in `points`, or around `center` without `points`), radius?: length (around `center`, without `points`), angle?: deg counterclockwise (with diameter or radius: the direction from that point or from the center to the circle's other point, default 0, to the right), anchors?: \"standard\"|\"points\" (default standard: four anchors at 0°, 90°, 180° and 270°; points: an anchor at each point and more between them so that no curve turns more than a quarter), select?: bool = true (false keeps the prior selection)} → {id, cx, cy, radius}: a circle with the current paint whose edge passes through the points, not pixel-aligned even while Align New Objects to Pixel Grid is on; two points that are the same, a point on `center`, three on one line, a diameter or radius of 0 or less, both of them, an angle without one, a radius without `center`, a circle reaching past the document's coordinate limit (4,000,000 pt on a standard canvas, 1,000,000,000 pt on an infinite canvas), or one too small for its edges to differ at its coordinates are an error, and nothing is drawn",
            has_doc,
            circle_through_points
        ),
        cmd!(
            "shape.curvatureCircle",
            "Curvature Circle",
            [],
            None,
            "{id, subpath?=0, segment, t: 0..1, convex?=false, constantRadius?=true, anchors?: \"standard\"|\"touch\" (default standard: a live ellipse with four anchors at 0°, 90°, 180° and 270°; touch: a path with an anchor where the circle touches the path and one every 90° from there), drawn?: bool (false; true: the path is where the blends that hold it place it, which differs from where it is stored inside a blend key that the blend moves or turns along its spine; with either value the circle follows the path itself, not the outline that a live effect such as Offset Path gives it), select?: bool = true (false keeps the prior selection)} → {id, cx, cy, radius, nominal}: a circle with the current paint that touches path `id` at `t` on the segment and bends as the path bends there (its circle of curvature), on the side the path bends toward, or on the other side with convex; with constantRadius, a segment that is the usual cubic of a circular arc of 90° or less gives a circle of that arc's own radius (nominal: true), on the concave side the arc's own circle, and with constantRadius false the cubic's own curvature at `t`; not pixel-aligned even while Align New Objects to Pixel Grid is on; a straight stretch, a cusp, a corner anchor (t 0 or 1 where two segments meet at an angle of more than half a degree and the anchor is not marked smooth with both handles pulled out, or where they turn by 90° or more; segments of no length between them are passed over, and an anchor reached past one is treated as not marked smooth), a guide, or a circle reaching past the canvas is an error, and nothing is drawn",
            has_doc,
            curvature_circle
        ),
        cmd!(
            "shape.line",
            "Line Segment",
            [],
            None,
            "{x1, y1, x2, y2, fill?: bool (Fill Line: the current fill, else none), join?: bool (default false), joinStart?: {id, end: \"start\"|\"end\", subpath?: index (default: the last open subpath)}, joinEnd?: {id, end, subpath?}, select?: bool = true (false keeps the prior selection)} → {id, joined?}. With `join`, an end of the line on an end of an editable open path (inside the isolated group in isolation mode, and not one that a blend draws turned or elsewhere) joins the line to that path, which keeps its look and, when one end joins, its direction (a path in the selection comes first); with both ends on open path ends the second path joins too, or the path closes when both are its own ends. The result then has `joined: true` and `id` is the joined path (or its compound path). `joinStart` and `joinEnd` (only with `join`) name the path ends that (x1, y1) and (x2, y2) are on, and then only the ends named join; one that is not an end of an editable open path at that point is an error. With `join`, a line whose ends are the same point is an error, and nothing is drawn",
            has_doc,
            line
        ),
        cmd!(
            "shape.spiral",
            "Spiral",
            [],
            None,
            "{cx, cy, radius, decay=80 (%), segments=10 (2..1000), clockwise?, rotation?: deg clockwise about (cx, cy), select?: bool = true (false keeps the prior selection)} (0: outer end at (cx + radius, cy)) → {id}",
            has_doc,
            spiral
        ),
        cmd!(
            "shape.arc",
            "Arc",
            [],
            None,
            "{x1, y1, x2, y2, baseAlong?: x|y (default x; at a positive slope an x arc leaves (x1, y1) along x and a y arc along y, a negative slope swaps them and 0 is a straight chord), closed?, fillArc?, slope?: −100…100 (default 100), rotation?: deg clockwise about (x1, y1), easeEnds?: bool (default: prefs easeArcEnds), join?: bool (default false), joinStart?: {id, end: \"start\"|\"end\", subpath?: index}, joinEnd?: {id, end, subpath?}, select?: bool = true (false keeps the prior selection)} or {x, y, lengthX, lengthY, reference?: 0–8 (default 0), baseAlong?: x|y (either case; default x), slope?: −100…100 (default 50), closed?, fillArc?, rotation?: deg clockwise about the reference point (x, y), easeEnds?: bool (default: prefs easeArcEnds), join?: bool (default false), joinStart?, joinEnd?, select?: bool = true (false keeps the prior selection)} (0: upright); easeEnds true draws an open arc whose slope is between 0 and ±100 as the quarter ellipse of slope ±100 blended with its straight chord, the chord weighted by 1 − |slope|/100, so each end leaves partly along the chord; a reference or baseAlong given as anything else (null included) or a slope outside its range is an error and draws nothing; `join` joins an open arc to the open paths whose ends its ends are on, and `joinStart` and `joinEnd` name the path ends that its first and last points are on, as in shape.line (the result then has `joined: true`), and with a closed arc, or one whose ends are the same point, is an error → {id, joined?}",
            has_doc,
            arc
        ),
        cmd!(
            "shape.threePointArc",
            "Three-Point Arc",
            [],
            None,
            "{start: [x, y], end: [x, y], through?: [x, y], toward?: [x, y], at?: \"start\"|\"end\" (default \"start\"; only with `toward`), join?: bool (default false), select?: bool = true (false keeps the prior selection)} → {id, cx, cy, radius, sweep, joined?}: an open circular arc from `start` to `end` in the current stroke (black when it is none) with no fill, its ends exactly at the two points (not pixel-aligned). With `through`, the arc passes through that point, an anchor of the path; with `toward`, it leaves the end `at` names heading toward that point (its tangent there). Give exactly one of `through` and `toward`; `at` with `through` is an error. `sweep` is the arc's turn in degrees, positive clockwise on the page. With `join`, an end of the arc on an end of an editable open path (inside the isolated group in isolation mode, and not one that a blend draws turned or elsewhere) joins the arc to that path, which keeps its look and, when one end joins, its direction (a path in the selection comes first); with both ends on open path ends the second path joins too, or the path closes when both are its own ends. The result then has `joined: true` and `id` is the joined path (or its compound path). A `join` that is not true or false is an error. Two points that are the same, three on one line, or an arc reaching past the canvas are an error, and nothing is drawn",
            has_doc,
            three_point_arc
        ),
        cmd!(
            "shape.rectangularGrid",
            "Rectangular Grid",
            [],
            None,
            "{x, y, width, height, rows=5, columns=5 (whole numbers from 0 to 999), rowSkew=0, columnSkew=0 (−500…500 %: + crowds the horizontal dividers toward the top, the vertical ones toward the right), frame=true (the outside as one rectangle, else its four sides), fill=false (the current fill, else none), rotation?: deg clockwise about the centre (0: upright), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            rect_grid
        ),
        cmd!(
            "shape.polarGrid",
            "Polar Grid",
            [],
            None,
            "{x, y, width, height, concentric=5, radial=5 (whole numbers from 0 to 999), concentricSkew=0, radialSkew=0 (−500…500 %: + crowds the ellipses toward the outside, the radial dividers clockwise of the top one), compound=false (the ellipses pair up into compound-path rings), fill=false (the current fill, else none), rotation?: deg clockwise about the centre (0: upright), select?: bool = true (false keeps the prior selection)} → {id}",
            has_doc,
            polar_grid
        ),
        cmd!(
            "path.create",
            "Create Path",
            [],
            None,
            "{anchors: [{x, y, in?: [x,y], out?: [x,y]}], onLayer?: layer id|null (draw normally on this layer), parent?: id (as shape.rectangle), memberOf?: id (as shape.rectangle), reversed?: bool = false (true: the path runs the other way), closed?: bool, d?: SVG path data, penRelation?: inferred point relation, keepUnpainted?: bool = false (an open path drawn while new art has no fill and no stroke gets a black stroke, and with true stays unpainted)} → {id}",
            has_doc,
            path_create
        ),
        cmd!(
            "view.drawMode",
            "Drawing Mode",
            [],
            Some("Shift+D"),
            "{mode?: normal|behind|inside} (inside needs one selected path, compound path or type; no param cycles normal → behind → inside → normal, going from behind back to normal when Draw Inside can't draw into the selection; when the Draw Inside target is isolated, drawing or pasting into it moves isolation to its clip group; when another document becomes current, Draw Inside turns into Draw Normal, and it comes back on the same object when that document is current again, unless a mode was picked meanwhile or the object was deleted; reverting the current document ends Draw Inside; Draw Behind stays on)",
            has_doc,
            draw_mode
        ),
        cmd!(
            "text.create",
            "Create Text",
            [],
            None,
            "{x, y, text, parent?: id (a shown, unlocked layer or group: the type goes on top of its contents, whatever the drawing mode; default: where the Type tools put new type; refused: a Shaper or Live Paint group, a compound shape, an Image Trace object, a dimension, a flare, an Objects on Path group and a plug-in's generated art, and a group inside one or inside a graph), rotation?: deg clockwise about x, y (0: level), vertical?: bool = false, size?: pt 0.1..1296 (outside it: an error, and no type is made), font?: family, style? (default Regular, or the family's closest style when it has no Regular), color? (#rrggbbaa and #rgba are refused; size, font, style and color left out come from `attrs`, else from [Normal Character Style] with the charAttrs of [Normal Paragraph Style] over it, the defaults unless the document redefined them), attrs?: {name: value} (character attributes the new type starts with, as charStyle.new takes them; the Type tools give the settings chosen with no type selected, text.newTypeStyle; default none), keepModel?: bool (as paint.setFill), area?: {width, height, fit?: none|autoHeight|shrinkText|block, fitMinPercent?, wordGap?, lineGap? (as text.areaOptions)}, placeholder?: bool (fill it with placeholder text instead, as the Type tools do with prefs placeholderText), justify?: \"auto\" (default: the start of each paragraph's direction)|\"left\"|\"center\"|\"right\"|\"justifyAll\" (point type: aligned on x, so \"center\" centres each line on the point and \"right\" ends it there; text.setStyle changes it later), leadingModel?: \"romanBaseline\"|\"emBoxTop\", charAlign?: \"romanBaseline\"|\"emBoxTop\"|\"emBoxCenter\"|\"emBoxBottom\"|\"icfTop\"|\"icfBottom\" (default: emBoxTop and emBoxCenter while the interface is in Japanese, else romanBaseline), charAlignFromInterface?: bool (the charAlign is the interface's default, not a choice: the charAlign of a style applied or changed later replaces it, as it replaces romanBaseline, the default, where the type's styles set no charAlign; default: false with a charAlign given, else true)} → {id, bounds: {x, y, width, height} (the new type's box as document.inspect reports it, after justify), overflow?: [id] (area type whose text doesn't fit its frame: the lines past it aren't drawn; left out when it fits), warning?: text (the font or style given isn't available: the type is drawn in the fallback font or the family's closest style), warningDetails?: [each warning by itself]}; new area type gets Auto Size (fit autoHeight) when the autoSizeAreaType preference is on. When new art's template is more than one plain fill and stroke (New Art Has Basic Appearance off) or comes from a graphic style picked with nothing selected, the type takes its fills, strokes and effects, and with Override Character Color on its characters lose the fill and stroke those paint (a `color` given keeps the fill); type with a style's look also takes the style's opacity and blend mode and is linked to it (in the document the style was picked in; elsewhere it is not linked), and its placed gradients fit the frame text wrap gives it",
            has_doc,
            text_create
        ),
    ]
}

/// Insert a new object looking like `look` (drawing modes apply); select it.
pub(crate) fn add_look(s: &mut Session, label: &str, kind: NodeKind, look: NewArt, name: Option<String>) -> Result<Value> {
    insert_look(s, label, kind, look, name, true)
}

/// [`add_look`] that selects the new object only when `select` is set; otherwise the selection
/// stays as it was.
pub(crate) fn insert_look(s: &mut Session, label: &str, kind: NodeKind, look: NewArt, name: Option<String>, select: bool) -> Result<Value> {
    insert_look_turned(s, label, kind, look, name, select, 0.0, Placing::ALIGNED)
}

/// How a new object goes into the document.
#[derive(Clone, Copy)]
struct Placing<'a> {
    /// Optional Pen inference to attach after the new artwork has been placed.
    pen_relation: Option<&'a Value>,
    /// Respect the document's Align New Objects to Pixel Grid setting.
    align: bool,
    /// Reverse the direction of the new path, as `path.reverse` does.
    reversed: bool,
    /// Put the new path on top of the contents of this compound path or group, with the paint and
    /// pixel alignment `node.move` gives a path there ([`super::layer::NodeMove`]).
    member_of: Option<NodeId>,
    /// The coordinates are where the canvas shows the new object, which a blend can draw away from
    /// where the container stores it ([`drawing_into`]); else they are the stored ones.
    drawn: bool,
}

impl Placing<'_> {
    const ALIGNED: Self = Self { align: true, reversed: false, member_of: None, drawn: true, pen_relation: None };
    const UNALIGNED: Self = Self { align: false, ..Self::ALIGNED };

    /// The placing the `reversed` and `memberOf` of command `cmd` ask for ([`on_layer`] checks the
    /// container). In a container that `parent` or `memberOf` names, the coordinates are those of its
    /// stored contents.
    fn given(p: &Value, align: bool, cmd: &str) -> Result<Self> {
        let member_of = object_param(p, "memberOf", cmd)?;
        let drawn = member_of.is_none() && object_param(p, "parent", cmd)?.is_none();
        Ok(Self { align, reversed: switch_or(p, "reversed", false, cmd)?, member_of, drawn, pen_relation: None })
    }
}

/// Insert a new object at the top of the insertion parent with the current paint and new-art
/// template, made turned by a `rotation` param (degrees, clockwise on the page), selecting it when asked:
/// its bounding box turns with it, as after the Rotate tool.
fn add_art_turned(s: &mut Session, label: &str, kind: NodeKind, rotation: f64, placing: Placing, select: bool) -> Result<Value> {
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    insert_look_turned(s, label, kind, look, None, select, bbox_turn(rotation), placing)
}

/// [`add_art_turned`] for an object whose geometry must stay where it was computed: it is not
/// pixel-aligned, even while the document's Align New Objects to Pixel Grid is on.
fn add_art_unaligned(s: &mut Session, label: &str, kind: NodeKind) -> Result<Value> {
    add_art_turned(s, label, kind, 0.0, Placing::UNALIGNED, true)
}

/// The bounding-box angle (counter-clockwise, as `Node::bbox_angle` and the Rotate tool keep it)
/// of an object made with the clockwise `rotation` param: 0 exactly for none, a whole turn or a
/// non-finite angle, so such objects are as they were.
pub(super) fn bbox_turn(rotation: f64) -> f64 {
    if !rotation.is_finite() {
        return 0.0;
    }
    let a = craft_geom::normalize_deg(-rotation);
    if a == 0.0 { 0.0 } else { a }
}

/// A polygon's, star's, spiral's or flare's `rotation` when it is the base orientation turned by
/// General › Constrain Angle (a Shift-drawn or click-made one), so its bounding box turns with it;
/// else 0: a polygon turned by the drag's direction keeps its box on the page's axes.
pub(super) fn constrained_turn(s: &Session, rotation: f64) -> f64 {
    match craft_geom::constrain_rotation(s.prefs.constrain_angle) {
        Some(r) if rotation.is_finite() && craft_geom::normalize_deg(r - rotation).abs() < 1e-9 => rotation,
        _ => 0.0,
    }
}

/// [`insert_look`] with the new object's bounding box turned to `bbox_angle`, placed as `placing`
/// says, all in one edit. With [`Placing::align`], a new path or compound path is pixel-aligned
/// while the document's Align New Objects to Pixel Grid is on.
#[allow(clippy::too_many_arguments)]
fn insert_look_turned(
    s: &mut Session,
    label: &str,
    kind: NodeKind,
    look: NewArt,
    name: Option<String>,
    select: bool,
    bbox_angle: f64,
    placing: Placing,
) -> Result<Value> {
    insert_finished(s, label, kind, look, name, select, bbox_angle, placing, |_| ())
}

/// [`insert_look`] of a path that takes the numbers of the shape `cs` in the same edit.
pub(crate) fn insert_shape(s: &mut Session, label: &str, kind: NodeKind, look: NewArt, name: Option<String>, cs: &CustomShape) -> Result<Value> {
    insert_finished(s, label, kind, look, name, true, 0.0, Placing::ALIGNED, |n| cs.write_to_node(n))
}

/// [`insert_look_turned`] with `finish` run on the new object where it is drawn, before it goes in.
#[allow(clippy::too_many_arguments)]
fn insert_finished(
    s: &mut Session,
    label: &str,
    kind: NodeKind,
    look: NewArt,
    name: Option<String>,
    select: bool,
    bbox_angle: f64,
    Placing { align, reversed, member_of, drawn, pen_relation }: Placing,
    finish: impl FnOnce(&mut Node),
) -> Result<Value> {
    let parent = s.doc()?.target_parent()?;
    let mode = s.draw_mode;
    let inside = s.draw_inside;
    let behind_of = s.doc()?.selection.in_paint_order(&s.doc()?.doc).first().copied();
    // What holds the new object. Draw Inside's clip group is drawn as the object it is made for.
    let container = {
        let d = &s.doc()?.doc;
        match (mode, inside) {
            (crate::DrawMode::Inside, Some(target)) if d.node(target).is_some() => Some(target),
            (crate::DrawMode::Behind, _) => behind_of.and_then(|b| d.position(b)).map_or(parent, |(par, ..)| par),
            _ => parent,
        }
    };
    let insert = |d: &mut vectorcraft_doc::Document, sel: &mut vectorcraft_doc::Selection, art: CanvasArt| {
        let id = d.alloc_id();
        let mut n = Node::new(id, kind);
        look.apply(d, &mut n);
        if align {
            look.align(d, &mut n);
        }
        n.name = name;
        n.bbox_angle = bbox_angle;
        finish(&mut n);
        art.store(&mut n);
        // A shape snaps to the pixel grid where it is stored, as the live shape it is drawn as: a
        // reversed path and a compound path's member are plain paths, whose curves do not snap.
        if reversed || member_of.is_some() {
            super::object::snap_if_aligned(&mut n);
        }
        if reversed {
            let flip = vec![true; n.path_data().map_or(0, |path| path.subpaths.len())];
            super::path::reverse_subpaths(&mut n, &flip);
        }
        let pre = wrap_snapshot(d, &n, &look);
        let mut into = None;
        match (mode, inside) {
            (crate::DrawMode::Inside, Some(target)) if d.node(target).is_some() => {
                let group = draw_inside_group(d, target)?;
                d.insert(Some(group), draw_inside_index(d, group), n)?;
                into = Some((target, group));
            }
            (crate::DrawMode::Behind, _) => match behind_of.and_then(|b| d.position(b)) {
                Some((par, idx, _)) => {
                    d.insert(par, idx, n)?;
                }
                None => {
                    d.insert(parent, 0, n)?;
                }
            },
            _ => {
                d.insert(parent, usize::MAX, n)?;
            }
        }
        place_after_wrap(d, pre, id, &look);
        if member_of.is_some() {
            super::layer::NodeMove::plan(d, id, member_of, usize::MAX, "node.move")?.apply(d, sel)?;
        }
        if pen_relation.is_some() {
            super::parametric::infer::placed(d, id, 0, pen_relation)?;
        }
        if select {
            sel.set([id]);
        }
        Ok((id, into))
    };
    let (id, into) = drawing_into(s, container.filter(|_| drawn), |s, art| {
        s.edit_with_unselected_geometry(label, |d, sel| insert(d, sel, art), |result| (!select).then_some(result.0))
    })?;
    if let Some((target, group)) = into {
        isolate_draw_inside_group(s, target, group)?;
    }
    Ok(json!({ "id": id.0 }))
}

/// Draw Inside's clip group for `target`, the object new art goes inside: the clip group `target`
/// already is the clipping path of, else one made where `target` was, with `target` as its
/// clipping path. `target` keeps its appearance, so its fills paint behind the art drawn inside it
/// and its strokes over that art, unclipped ([`Node::clip_paint`], #8753). New art and pastes go
/// in at [`draw_inside_index`].
pub(crate) fn draw_inside_group(d: &mut vectorcraft_doc::Document, target: NodeId) -> Result<NodeId> {
    if let Some(p) = d.parent_of(target)
        && d.node(p).is_some_and(|pn| matches!(&pn.kind, NodeKind::Group { clip: true, .. } if pn.clipping_path().is_some_and(|c| c.id == target)))
    {
        return Ok(p);
    }
    let (par, idx, _) = d.position(target).ok_or(crate::EngineError::NoNode(target))?;
    let gid = d.alloc_id();
    let mut group = Node::new(gid, NodeKind::Group { children: vec![], clip: true });
    // The clipping path of a clipping layer goes on clipping it from inside the group.
    super::object::mark_replacement(d, &[target], &mut group);
    d.keep_template_sources(&[target], |d| {
        d.insert(par, idx + 1, group)?;
        d.move_node(target, Some(gid), 0)
    })?;
    if let Some(path) = d.node_mut(target) {
        path.set_clipping_path(true);
    }
    Ok(gid)
}

/// Where art drawn or pasted inside clip group `group` goes among its members: on top of the art in
/// it, right under a clipping path that is on top, so the clipping path stays there. A clipping
/// path moved under some of the art stays where it is, and new art goes on top of everything.
pub(crate) fn draw_inside_index(d: &vectorcraft_doc::Document, group: NodeId) -> usize {
    let Some((children, clip)) = d.node(group).and_then(|g| Some((g.children()?, g.clipping_path_index()?))) else { return usize::MAX };
    if children.iter().skip(clip + 1).all(|c| c.is_ruler_guide()) { clip } else { usize::MAX }
}

/// Draw Inside into the isolated object (#3705): isolation mode moves to the clip group the art
/// went into ([`draw_inside_group`]), so what is drawn or pasted inside the object is in isolation
/// mode with it, shown undimmed and picked by clicks, instead of locked beside it. Art added in
/// isolation mode belongs with what is isolated: it takes the isolated art's place when the mode
/// ends (<https://helpx.adobe.com/illustrator/desktop/manage-objects/select-objects/isolate-objects.html>).
/// A drag's next preview, replayed on the drag's snapshot, makes the group again under the same
/// id, so isolation stays on it; cancelling the drag restores the isolation it began with.
pub(crate) fn isolate_draw_inside_group(s: &mut Session, target: NodeId, group: NodeId) -> Result<()> {
    let st = s.doc_mut()?;
    if st.isolation == Some(target) {
        st.isolation = Some(group);
    }
    Ok(())
}

/// Why Draw Inside can't start: [`draw_inside_target`] finds no object to draw into.
pub const DRAW_INSIDE_NEEDS_TARGET: &str = "Draw Inside needs exactly one selected path, compound path or text";

/// The object Draw Inside would draw into: the one selected object, when it is a path, a compound
/// path or type.
pub fn draw_inside_target(st: &crate::DocState) -> Option<NodeId> {
    let first = st.selection.objects.first().copied()?;
    let fits = matches!(st.doc.node(first).map(|n| &n.kind), Some(NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)));
    (fits && st.selection.len() == 1).then_some(first)
}

fn draw_mode(s: &mut Session, p: &Value) -> Result<Value> {
    let mode = match super::recorded_text(p, "mode", "view.drawMode")? {
        Some("behind") => crate::DrawMode::Behind,
        Some("inside") => crate::DrawMode::Inside,
        Some("normal") => crate::DrawMode::Normal,
        // Cycling (Shift+D): Draw Behind goes on to Draw Inside only when it can draw inside the
        // selection, else back to Draw Normal (#3705: with one group selected it stayed in Draw
        // Behind).
        None => match s.draw_mode {
            crate::DrawMode::Normal => crate::DrawMode::Behind,
            crate::DrawMode::Behind if draw_inside_target(s.doc()?).is_some() => crate::DrawMode::Inside,
            _ => crate::DrawMode::Normal,
        },
        Some(o) => return Err(bad("view.drawMode", format!("unknown mode `{o}`"))),
    };
    if mode == crate::DrawMode::Inside {
        match draw_inside_target(s.doc()?) {
            Some(t) => s.draw_inside = Some(t),
            None => return Err(bad("view.drawMode", DRAW_INSIDE_NEEDS_TARGET)),
        }
    } else {
        s.draw_inside = None;
    }
    s.draw_mode = mode;
    s.draw_mode_picks = s.draw_mode_picks.wrapping_add(1);
    Ok(json!({ "mode": mode }))
}

fn path_kind(path: PathData, live: Option<LiveShape>) -> NodeKind {
    NodeKind::Path { path, rule: FillRule::NonZero, live: live.map(Box::new), clipping: false, guide: false }
}

/// A click-to-size shape dialog's command `cmd` with `params` drawn along General › Constrain
/// Angle, as the reference app draws new objects along it
/// (<https://helpx.adobe.com/illustrator/desktop/manage-objects/arrange-objects/rotate-objects-by-specific-angles.html>):
/// a box (rectangle, ellipse, grid) runs along the turned axes from `pivot`, the point the dialog
/// placed at the click (its top-left corner `x`, `y`, or a grid's reference point), which stays
/// put; an arc sized by its lengths turns about its reference point `x`, `y`, which the dialog
/// placed at the click; a polygon, star or spiral turns its base orientation about its centre. The params as they are at
/// 0° or a whole turn, for other commands and when they already carry a `rotation`.
pub fn constrain_click(s: &Session, cmd: &str, mut params: Value, pivot: Point) -> Value {
    let base = s.prefs.constrain_angle;
    let (Some(rotation), Some(axes)) = (craft_geom::constrain_rotation(base), craft_geom::constrain_axes(base)) else { return params };
    let Some(o) = params.as_object_mut().filter(|o| !o.contains_key("rotation")) else { return params };
    match cmd {
        "shape.rectangle" | "shape.ellipse" | "shape.rectangularGrid" | "shape.polarGrid" => {
            let num = |k: &str| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
            let (Some(x), Some(y), Some(w), Some(h)) = (num("x"), num("y"), num("width"), num("height")) else { return params };
            // The box's centre along the turned axes from the pivot; the command turns it there.
            let c = pivot + (axes * Point::new(x + w / 2.0 - pivot.x, y + h / 2.0 - pivot.y)).to_vec2();
            o.insert("x".into(), json!(c.x - w / 2.0));
            o.insert("y".into(), json!(c.y - h / 2.0));
            o.insert("rotation".into(), json!(rotation));
        }
        "shape.polygon" | "shape.star" | "shape.spiral" => {
            o.insert("rotation".into(), json!(rotation));
        }
        "shape.arc" if o.contains_key("lengthX") || o.contains_key("lengthY") => {
            o.insert("rotation".into(), json!(rotation));
        }
        _ => {}
    }
    params
}

fn rect_of(p: &Value, cmd: &str) -> Result<Rect> {
    let x = f64_req(p, "x", cmd)?;
    let y = f64_req(p, "y", cmd)?;
    let w = f64_req(p, "width", cmd)?;
    let h = f64_req(p, "height", cmd)?;
    if !(w.is_finite() && h.is_finite()) {
        return Err(bad(cmd, "invalid size"));
    }
    Ok(Rect::new(x, y, x + w, y + h).abs())
}

fn rect_transform(r: Rect, p: &Value, cmd: &str) -> Result<Affine> {
    let rotation = if p.get("rotation").is_some() { f64_req(p, "rotation", cmd)? } else { 0.0 };
    if !rotation.is_finite() {
        return Err(bad(cmd, "rotation must be finite"));
    }
    if rotation == 0.0 {
        return Ok(Affine::translate(r.origin().to_vec2()));
    }
    // Exact at quarter turns (a Constrain Angle of 90°).
    Ok(Affine::translate(r.center().to_vec2()) * craft_geom::rotate_deg(rotation) * Affine::translate((-r.width() / 2.0, -r.height() / 2.0)))
}

fn rectangle(s: &mut Session, p: &Value) -> Result<Value> {
    let radius = super::number_at_least(p, "radius", 0.0, 0.0, "shape.rectangle")?;
    let r = rect_of(p, "shape.rectangle")?;
    let live = LiveShape::Rectangle {
        w: r.width(),
        h: r.height(),
        radii: [radius; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: rect_transform(r, p, "shape.rectangle")?,
    };
    let label = if radius > 0.0 { "Rounded Rectangle" } else { "Rectangle" };
    let align = switch_or(p, "align", true, "shape.rectangle")?;
    let select = switch_or(p, "select", true, "shape.rectangle")?;
    let placing = Placing::given(p, align, "shape.rectangle")?;
    add_art_turned(s, label, path_kind(live.to_path(), Some(live)), f64_or(p, "rotation", 0.0), placing, select)
}

/// The most anchors `shape.ellipse` draws, as many as a polygon's sides.
const MAX_ELLIPSE_ANCHORS: u64 = 1000;

fn ellipse(s: &mut Session, p: &Value) -> Result<Value> {
    let r = rect_of(p, "shape.ellipse")?;
    // One message for every number that is not a whole count in range (a fraction, a negative,
    // 0, 1, too many); a value that is not a number gets `number_or`'s.
    let (key, min, max) = ("anchors", 2, MAX_ELLIPSE_ANCHORS);
    let n = number_or(p, key, 4.0, "shape.ellipse")?;
    if n.fract() != 0.0 || !(min as f64..=max as f64).contains(&n) {
        return Err(bad("shape.ellipse", format!("`{key}` must be a whole number between {min} and {max} (got {n})")));
    }
    let x = n as u64;
    let select = switch_or(p, "select", true, "shape.ellipse")?;
    let placing = Placing::given(p, true, "shape.ellipse")?;
    let xf = rect_transform(r, p, "shape.ellipse")?;
    let rotation = f64_or(p, "rotation", 0.0);
    // Another count than 4 is live by the preference. A saved step without `live` was recorded
    // before the preference existed, so it draws the plain path it drew then.
    let keep = switch_or(p, "live", x == 4 || (s.prefs.keep_ellipse_anchors_live && !s.replaying()), "shape.ellipse")?;
    if x != 4 {
        s.note_journal("live", json!(keep));
    }
    let live = LiveShape::Ellipse { w: r.width(), h: r.height(), pie: (0.0, 360.0), xf, anchors: x as u32 };
    add_art_turned(s, "Ellipse", path_kind(live.to_path(), keep.then_some(live)), rotation, placing, select)
}

/// A live ellipse whose edge passes through two or three points: `points`, or the two or three
/// selected anchor points ([`selected_anchor_points`]). Two points are the ends of a diameter. A
/// size gives the circle from one point or a center ([`sized_circle`]). With
/// `anchors: "points"` the circle is a plain path with an anchor at each point
/// ([`shapes::circle_with_anchors_at`]); otherwise it is a live ellipse. One undo step, named as an
/// Ellipse tool drag is.
fn circle_through_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shape.circleThroughPoints";
    const SAME: &str = "no circle passes through these points: two are the same or all three lie on one line";
    let (center, radius, points) = match p.get("center") {
        // A size given as a number.
        _ if SIZE_KEYS.iter().any(|k| crate::cmd::given(p, k).is_some()) => sized_circle(p, C)?,
        // From a center: the circle at `center` whose edge passes through the one point. A null
        // `center` is refused, as a null `points` with a center is.
        Some(c) => {
            let one = p.get("points").and_then(Value::as_array).and_then(|v| match v.as_slice() {
                [q] => pair(q),
                _ => None,
            });
            let (c, q) = pair(c).zip(one).ok_or_else(|| bad(C, "`center` must be an [x, y] pair of numbers, with one [x, y] pair in `points`"))?;
            let r = c.distance(q);
            if r == 0.0 {
                return Err(bad(C, "the point in `points` is on `center`"));
            }
            if !r.is_finite() {
                return Err(bad(C, "result would exceed the canvas (coordinates out of range)"));
            }
            (c, r, vec![q])
        }
        None => {
            let points = match crate::cmd::given(p, "points") {
                Some(v) => two_or_three_points(v).ok_or_else(|| bad(C, "`points` must be two or three [x, y] pairs of numbers"))?,
                None => selected_anchor_points(s)?.ok_or_else(|| bad(C, "direct-select two or three anchor points, or give `points`"))?,
            };
            let (c, r) = shapes::circle_through_points(&points).ok_or_else(|| bad(C, SAME))?;
            (c, r, points)
        }
    };
    let key = "anchors";
    let at_points = match p.get(key).map(Value::as_str) {
        None | Some(Some("standard")) => false,
        Some(Some("points")) => true,
        Some(_) => return Err(bad(C, format!("`{key}` must be one of {}", "standard, points"))),
    };
    let r = Rect::new(center.x - radius, center.y - radius, center.x + radius, center.y + radius);
    // A radius below the step between doubles at the center leaves opposite edges on one number.
    if !(r.width() > 0.0 && r.height() > 0.0) {
        return Err(bad(C, "the circle is too small to draw at these coordinates"));
    }
    // Not pixel-aligned: the circle stays through the points.
    let mut out = if at_points {
        add_art_unaligned(s, "Ellipse", path_kind(shapes::circle_with_anchors_at(center, radius, &points), None))?
    } else {
        let live = LiveShape::Ellipse { w: r.width(), h: r.height(), pie: (0.0, 360.0), xf: Affine::translate(r.origin().to_vec2()), anchors: 4 };
        add_art_unaligned(s, "Ellipse", path_kind(live.to_path(), Some(live)))?
    };
    out["cx"] = json!(center.x);
    out["cy"] = json!(center.y);
    out["radius"] = json!(radius);
    Ok(out)
}

/// The params that give a circle's size, or the direction it is drawn in, by number.
const SIZE_KEYS: [&str; 3] = ["diameter", "radius", "angle"];

/// The center, radius and points of the circle `p` gives `cmd` by its size: `diameter` from the one
/// point in `points` in the direction `angle`, or `diameter` or `radius` around `center`, with its
/// point on the outline at `angle`.
fn sized_circle(p: &Value, cmd: &str) -> Result<(Point, f64, Vec<Point>)> {
    use vectorcraft_tools::value_box::point_at;
    let given = |key: &str| crate::cmd::given(p, key);
    let size = |key: &str| super::pathops::length_given(p, key, cmd);
    let angle = number_or(p, "angle", 0.0, cmd)?;
    let (diameter, radius) = match (size("diameter")?, size("radius")?) {
        (Some(d), None) => (d, d / 2.0),
        (None, Some(r)) if given("center").is_some() => (r * 2.0, r),
        (None, Some(_)) => return Err(bad(cmd, "`radius` needs `center`")),
        (Some(_), Some(_)) => return Err(bad(cmd, "give `diameter` or `radius`, not both")),
        (None, None) => return Err(bad(cmd, "`angle` needs `diameter` or `radius`")),
    };
    if !(radius > 0.0 && diameter.is_finite() && angle.is_finite()) {
        return Err(bad(cmd, "the circle's size must be greater than 0"));
    }
    if let Some(c) = given("center") {
        if given("points").is_some() {
            return Err(bad(cmd, "with `center`, give `points` or a size, not both"));
        }
        let c = pair(c).ok_or_else(|| bad(cmd, "`center` must be an [x, y] pair of numbers"))?;
        return Ok((c, radius, vec![point_at(c, radius, angle)]));
    }
    let one = given("points").and_then(Value::as_array).and_then(|v| match v.as_slice() {
        [q] => pair(q),
        _ => None,
    });
    let a = one.ok_or_else(|| bad(cmd, "with `diameter`, `points` must hold one [x, y] pair of numbers, or give `center`"))?;
    Ok((point_at(a, radius, angle), radius, vec![a, point_at(a, diameter, angle)]))
}

/// The point an `[x, y]` pair of finite numbers gives.
fn pair(v: &Value) -> Option<Point> {
    match v.as_array().map(Vec::as_slice) {
        Some([x, y]) => x.as_f64().zip(y.as_f64()).filter(|(x, y)| x.is_finite() && y.is_finite()).map(|(x, y)| Point::new(x, y)),
        _ => None,
    }
}

/// The two or three points `[[x, y], [x, y]]` or `[[x, y], [x, y], [x, y]]` holds, each pair two
/// finite numbers.
fn two_or_three_points(v: &Value) -> Option<Vec<Point>> {
    match v.as_array() {
        Some(pairs) if matches!(pairs.len(), 2 | 3) => pairs.iter().map(pair).collect(),
        _ => None,
    }
}

/// Where the canvas shows the selected anchor points, when there are two or three. They are counted as
/// the other anchor commands count them ([`super::path::anchor_targets`]): a selected path with
/// anchors picked by Direct Selection gives those, and a path selected whole gives all of its own.
/// A selected segment's ends are not selected anchor points, so a selection with segments gives
/// none; so does a selection holding an object that is not a path, or an anchor that is gone.
fn selected_anchor_points(s: &Session) -> Result<Option<Vec<Point>>> {
    let st = s.doc()?;
    if st.selection.segments.values().any(|set| !set.is_empty()) {
        return Ok(None);
    }
    let mut points = Vec::with_capacity(4);
    for id in &st.selection.objects {
        let Some(n) = drawn_object(&st.doc, *id) else { return Ok(None) };
        let Some(pd) = n.path_data() else { return Ok(None) };
        match st.selection.anchors.get(id) {
            Some(set) => {
                for &(si, ai) in set.iter().take(4) {
                    let Some(a) = pd.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)) else { return Ok(None) };
                    points.push(a.p);
                }
            }
            None => points.extend(pd.anchors().take(4).map(|(_, _, a)| a.p)),
        }
        if points.len() > 3 {
            return Ok(None);
        }
    }
    Ok(matches!(points.len(), 2 | 3).then_some(points))
}

/// A live ellipse that touches a path at a point with the path's curvature there
/// ([`curvature::curvature_circle_on_with`]); with `anchors: "touch"`, a plain path with an anchor
/// at the point it touches and one every 90° from there ([`shapes::circle_with_anchors_at`]). With
/// `drawn: true`, the path is where the blends that hold it place it ([`drawn_object`]); its live
/// effects do not count. One undo step, named as an Ellipse tool drag is.
fn curvature_circle(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shape.curvatureCircle";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = index_opt(p, "subpath", C)?.unwrap_or(0);
    let seg = index_opt(p, "segment", C)?.ok_or_else(|| bad(C, "missing segment"))?;
    let t = f64_req(p, "t", C)?;
    if !(0.0..=1.0).contains(&t) {
        return Err(bad(C, "`t` must be from 0 to 1"));
    }
    let convex = switch_or(p, "convex", false, C)?;
    let arcs = switch_or(p, "constantRadius", true, C)?;
    let on_canvas = switch_or(p, "drawn", false, C)?;
    let key = "anchors";
    let at_touch = match p.get(key).map(Value::as_str) {
        None | Some(Some("standard")) => false,
        Some(Some("touch")) => true,
        Some(_) => return Err(bad(C, format!("`{key}` must be one of {}", "standard, touch"))),
    };
    // Whether the path measured is where the canvas shows it, so that its circle is too.
    let shown = on_canvas || drawn_transform(&s.doc()?.doc, id) == Affine::IDENTITY;
    let found = {
        let doc = &s.doc()?.doc;
        let node = if on_canvas { drawn_object(doc, id) } else { doc.node(id).map(Cow::Borrowed) };
        let node = node.ok_or(EngineError::NoNode(id))?;
        if node.is_guide() {
            return Err(bad(C, "a guide has no curvature circle"));
        }
        let path = node.path_data().ok_or_else(|| bad(C, format!("object {id} is not a path")))?;
        let sp = path.subpaths.get(si).ok_or_else(|| bad(C, "no such subpath"))?;
        if seg >= sp.segment_count() {
            return Err(bad(C, "no such segment"));
        }
        curvature::curvature_circle_on_with(sp, seg, t, convex, arcs)
    };
    let circle = found.map_err(|e| match e {
        NoCircle::Straight => bad(C, "the path is straight there, so no circle matches its curvature"),
        NoCircle::Cusp => bad(C, "the path has a cusp there, so it has no single curvature"),
        NoCircle::Corner => bad(C, "the path has a corner there, so it has no single curvature"),
    })?;
    let (center, radius) = (circle.center, circle.radius);
    let r = Rect::new(center.x - radius, center.y - radius, center.x + radius, center.y + radius);
    let (path, live) = if at_touch {
        (shapes::circle_with_anchors_at(center, radius, &[circle.at]), None)
    } else {
        let live = LiveShape::Ellipse { w: r.width(), h: r.height(), pie: (0.0, 360.0), xf: Affine::translate(r.origin().to_vec2()), anchors: 4 };
        (live.to_path(), Some(live))
    };
    // The bounds of the path drawn: started where it touches, its cubics reach a little past the
    // circle.
    let limit = crate::coord_limit();
    if path.bounds().is_none_or(|b| ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= limit)) {
        return Err(bad(C, "the circle that matches the path there would reach past the canvas"));
    }
    // Not pixel-aligned: the circle stays on the path.
    let placing = Placing { drawn: shown, ..Placing::UNALIGNED };
    let mut out = add_art_turned(s, "Ellipse", path_kind(path, live), 0.0, placing, true)?;
    out["cx"] = json!(center.x);
    out["cy"] = json!(center.y);
    out["radius"] = json!(radius);
    out["nominal"] = json!(circle.nominal);
    Ok(out)
}

/// The nonnegative whole-number count `p` gives for `key` (`5` or `5.0`), read by [`number_or`].
pub(super) fn count_or(p: &Value, key: &str, default: f64, cmd: &str) -> Result<f64> {
    let n = number_or(p, key, default, cmd)?;
    if n.is_finite() && n >= 0.0 && n.fract() == 0.0 {
        Ok(n)
    } else {
        Err(bad(cmd, format!("`{key}` must be a whole number of at least 0, not {n}")))
    }
}

/// The count of a shape's sides, points or segments, as [`count_or`] reads it: from `least` to 1000.
fn part_count(p: &Value, key: &str, default: f64, least: f64, cmd: &str) -> Result<u32> {
    let count = count_or(p, key, default, cmd)?;
    super::in_range(count, key, (least, 1000.0), cmd).map(|n| n as u32)
}

fn edge_length(p: &Value, command: &str) -> Result<Option<f64>> {
    if super::given(p, "edgeLength").is_none() {
        return Ok(None);
    }
    let edge = super::number_or(p, "edgeLength", 0.0, command)?;
    if edge <= 0.0 {
        return Err(bad(command, "edgeLength must be greater than zero"));
    }
    Ok(Some(edge))
}

fn polygon(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shape.polygon";
    let c = Point::new(f64_req(p, "cx", C)?, f64_req(p, "cy", C)?);
    check_numbers(p, &["rotation"], C)?;
    let sides = part_count(p, "sides", 6.0, 3.0, C)?;
    let edge = edge_length(p, C)?;
    let r = match edge {
        Some(edge) => {
            check_numbers(p, &["radius"], C)?;
            edge / (2.0 * (std::f64::consts::PI / f64::from(sides)).sin())
        }
        None => f64_req(p, "radius", C)?.abs(),
    };
    if !r.is_finite() {
        return Err(bad(C, "edgeLength gives a radius outside the supported range"));
    }
    let rot = f64_or(p, "rotation", 0.0);
    let xf = Affine::translate(c.to_vec2()) * craft_geom::rotate_deg(rot);
    let live = LiveShape::Polygon { radius: r, sides, xf, radii: vec![], kinds: vec![], radii_relative: false };
    let select = switch_or(p, "select", true, C)?;
    let placing = Placing::given(p, edge.is_none(), C)?;
    add_art_turned(s, "Polygon", path_kind(live.to_path(), Some(live)), constrained_turn(s, rot), placing, select)
}

fn star(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shape.star";
    let c = Point::new(f64_req(p, "cx", C)?, f64_req(p, "cy", C)?);
    let edge = edge_length(p, C)?;
    let mut r1 = if edge.is_some() { number_or(p, "radius1", 1.0, C)? } else { f64_req(p, "radius1", C)? }.abs();
    check_numbers(p, &["radius2", "rotation"], C)?;
    let mut r2 = f64_or(p, "radius2", r1 / 2.0).abs();
    let n = part_count(p, "points", 5.0, 2.0, C)?;
    if let Some(edge) = edge {
        let largest = r1.max(r2);
        if largest == 0.0 {
            return Err(bad(C, "edgeLength needs at least one nonzero radius"));
        }
        let (outer, inner) = (r1 / largest, r2 / largest);
        let half_angle = std::f64::consts::PI / (2.0 * f64::from(n));
        let unit_edge = (outer - inner).hypot(2.0 * (outer * inner).sqrt() * half_angle.sin());
        let scale = edge / unit_edge;
        (r1, r2) = (scale * outer, scale * inner);
        if !r1.is_finite() || !r2.is_finite() {
            return Err(bad(C, "edgeLength gives radii outside the supported range"));
        }
    }
    let rot = f64_or(p, "rotation", 0.0);
    // A quarter or whole turn (a Constrain Angle of 90°, say) turns the upright star exactly.
    let xf = Affine::translate(c.to_vec2()) * craft_geom::rotate_deg(rot);
    // The star stays live: its point count and ratio can change later (`object.setLiveShape`).
    let live = LiveShape::Star { r1, r2, points: n, xf, radii: vec![], kinds: vec![], radii_relative: false };
    let select = switch_or(p, "select", true, C)?;
    let placing = Placing::given(p, edge.is_none(), C)?;
    add_art_turned(s, "Star", path_kind(live.to_path(), Some(live)), constrained_turn(s, rot), placing, select)
}

fn line(s: &mut Session, p: &Value) -> Result<Value> {
    line_with_join(s, p, false)
}

fn line_with_join(s: &mut Session, p: &Value, on_plane: bool) -> Result<Value> {
    let a = Point::new(f64_req(p, "x1", "shape.line")?, f64_req(p, "y1", "shape.line")?);
    let b = Point::new(f64_req(p, "x2", "shape.line")?, f64_req(p, "y2", "shape.line")?);
    let live = LiveShape::Line { a, b };
    // Lines are stroked and, unless Fill Line asks for the current fill, not filled.
    let fill = if switch_or(p, "fill", false, "shape.line")? { s.paint.fill.clone() } else { vectorcraft_color::Paint::None };
    let look = s.new_art_look(
        fill,
        if s.paint.stroke.is_none() { vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK) } else { s.paint.stroke.clone() },
        s.paint.stroke_width.max(0.1),
    );
    let select = switch_or(p, "select", true, "shape.line")?;
    if join_asked(p, "shape.line")? {
        if a.distance(b) < SAME_POINT {
            return Err(bad("shape.line", "`join` needs a line with a length"));
        }
        let ends = join_ends(s, p, a, b, "shape.line")?;
        if ends.0.is_some() || ends.1.is_some() {
            return unselected_if_asked(s, p, "shape.line", |s| joined(s, "Line", &live.to_path(), ends, on_plane));
        }
    }
    insert_look(s, "Line", path_kind(live.to_path(), Some(live)), look, None, select)
}

/// How near (document units) the two ends of a line or arc count as one point, and an end of a path as
/// on one of them ([`super::path::open_end_at`]).
const SAME_POINT: f64 = 1e-6;

/// An end of an open subpath, as [`super::path::open_end_at`] gives it.
type OpenEnd = (NodeId, usize, bool);

/// Finds open path ends at `a` and `b`. Skips the second if it repeats the first or would remove a clipping path.
fn open_ends_at(s: &Session, a: Point, b: Point) -> Result<(Option<OpenEnd>, Option<OpenEnd>)> {
    let st = s.doc()?;
    let find = |at| super::path::open_end_at(&st.doc, st.isolation, &st.selection.objects, at);
    let (start, end) = (find(a), find(b));
    Ok((start, end.filter(|end| Some(*end) != start && !takes_clipping_path(&st.doc, start, *end))))
}

/// Whether joining `end` into `start` takes away a clipping path ([`Document::join_takes_clipping_path`]).
fn takes_clipping_path(d: &Document, start: Option<OpenEnd>, end: OpenEnd) -> bool {
    start.is_some_and(|start| d.join_takes_clipping_path(start.0, end.0))
}

/// The `join` of `p`, off by default. `joinStart` or `joinEnd` without it is an error.
fn join_asked(p: &Value, cmd: &str) -> Result<bool> {
    let join = switch_or(p, "join", false, cmd)?;
    match ["joinStart", "joinEnd"].into_iter().find(|key| !join && p.get(*key).is_some()) {
        Some(key) => Err(bad(cmd, format!("{key} needs `join`"))),
        None => Ok(join),
    }
}

/// The path ends that the `join` of the line or arc from `a` to `b` joins: those that `joinStart` and
/// `joinEnd` of `p` name, and with neither given the ones [`open_ends_at`] finds.
fn join_ends(s: &Session, p: &Value, a: Point, b: Point, cmd: &str) -> Result<(Option<OpenEnd>, Option<OpenEnd>)> {
    let named = (named_end(s, p, "joinStart", a, cmd)?, named_end(s, p, "joinEnd", b, cmd)?);
    if named.0.is_none() && named.1.is_none() {
        return open_ends_at(s, a, b);
    }
    let doc = &s.doc()?.doc;
    // Both ends of a subpath of one anchor are that anchor.
    let anchor = |(id, si, at_first): OpenEnd| {
        let count = doc.node(id).and_then(|n| n.path_data()?.subpaths.get(si)).map_or(0, |sp| sp.anchors.len());
        (id, si, if at_first { 0 } else { count.saturating_sub(1) })
    };
    if named.0.map(anchor) == named.1.map(anchor) {
        return Err(bad(cmd, "joinStart and joinEnd must name different path ends"));
    }
    if named.1.is_some_and(|end| takes_clipping_path(doc, named.0, end)) {
        return Err(bad(cmd, "joinEnd is an end of a clipping path, which is not joined on to another path"));
    }
    Ok(named)
}

/// The path end that `key` of `p` names, `{id, end, subpath?}` with the last open subpath by default. One
/// that is not an end of an editable open path at `at` is an error.
fn named_end(s: &Session, p: &Value, key: &str, at: Point, cmd: &str) -> Result<Option<OpenEnd>> {
    let Some(v) = p.get(key) else { return Ok(None) };
    let id = object_param(v, "id", cmd)?.ok_or_else(|| bad(cmd, format!("{key} needs id")))?;
    let at_first = match str_param(v, "end") {
        Some("start") => true,
        Some("end") => false,
        _ => return Err(bad(cmd, format!("{key} end must be \"start\" or \"end\""))),
    };
    let st = s.doc()?;
    let last_open = || st.doc.node(id)?.path_data()?.subpaths.iter().rposition(|sp| !sp.closed && !sp.anchors.is_empty());
    index_opt(v, "subpath", cmd)?
        .or_else(last_open)
        .map(|si| (id, si, at_first))
        .filter(|end| super::path::is_open_end_at(&st.doc, st.isolation, *end, at))
        .map(Some)
        .ok_or_else(|| bad(cmd, format!("{key} is not an end of an editable open path at that end")))
}

/// Joins the open path to at least one of the given ends and selects the result in one undo step.
/// A perspective preflight refuses the join before editing.
fn joined(s: &mut Session, label: &str, path: &PathData, ends: (Option<OpenEnd>, Option<OpenEnd>), on_plane: bool) -> Result<Value> {
    if on_plane {
        refuse_perspective_join(s)?;
    }
    let sub = path.subpaths.first().ok_or_else(|| EngineError::Other("nothing to join".into()))?;
    let id = s.edit(label, |d, sel| {
        let id = super::path::join_arc(d, sub, ends.0, ends.1)?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0, "joined": true }))
}

/// Refuses to project a joined path onto a perspective plane, except when replaying a saved step.
pub(super) fn refuse_perspective_join(s: &Session) -> Result<()> {
    if s.replaying() {
        return Ok(());
    }
    Err(bad("perspective.draw", "a line or arc that joins a path is not drawn on a perspective plane"))
}

/// Runs a shape up to its first edit and refuses any join that would project the existing path.
pub(super) fn check_perspective_shape(s: &mut Session, spec: &CommandSpec, p: &Value) -> Result<()> {
    s.check_before_edit(|s| {
        if p.get("join").and_then(Value::as_bool) == Some(true) {
            match spec.id {
                "shape.line" => return line_with_join(s, p, true),
                "shape.arc" => return arc_with_join(s, p, true),
                "shape.threePointArc" => return three_point_arc_with_join(s, p, true),
                _ => {}
            }
        }
        super::run_spec(s, spec, p)
    })
}

fn spiral(s: &mut Session, p: &Value) -> Result<Value> {
    let rotation = if p.get("rotation").is_some() { f64_req(p, "rotation", "shape.spiral")? } else { 0.0 };
    if !rotation.is_finite() {
        return Err(bad("shape.spiral", "rotation must be finite"));
    }
    let c = Point::new(f64_req(p, "cx", "shape.spiral")?, f64_req(p, "cy", "shape.spiral")?);
    let segments = part_count(p, "segments", 10.0, 2.0, "shape.spiral")?;
    let path = shapes::spiral(
        c,
        f64_req(p, "radius", "shape.spiral")?,
        number_or(p, "decay", 80.0, "shape.spiral")?,
        segments,
        switch_or(p, "clockwise", true, "shape.spiral")?,
    );
    // The outer end turns clockwise from (cx + radius, cy) about the center; 0 and whole turns
    // leave the path as it is, and quarter turns are exact.
    let path = if bbox_turn(rotation) == 0.0 {
        path
    } else {
        let c = c.to_vec2();
        path.transformed(Affine::translate(c) * craft_geom::rotate_deg(rotation) * Affine::translate(-c))
    };
    add_art_turned(s, "Spiral", path_kind(path, None), constrained_turn(s, rotation), Placing::ALIGNED, true)
}

fn arc(s: &mut Session, p: &Value) -> Result<Value> {
    arc_with_join(s, p, false)
}

fn arc_with_join(s: &mut Session, p: &Value, on_plane: bool) -> Result<Value> {
    let rotation = if p.get("rotation").is_some() { f64_req(p, "rotation", "shape.arc")? } else { 0.0 };
    if !rotation.is_finite() {
        return Err(bad("shape.arc", "rotation must be finite"));
    }
    let closed = switch_or(p, "closed", false, "shape.arc")?;
    let join = join_asked(p, "shape.arc")?;
    if join && closed {
        return Err(bad("shape.arc", "`join` needs an open arc"));
    }
    let fill_arc = switch_or(p, "fillArc", false, "shape.arc")?;
    // A saved step without `easeEnds` was recorded before the preference existed and draws as then.
    let ease_ends = switch_or(p, "easeEnds", s.prefs.ease_arc_ends && !s.replaying(), "shape.arc")?;
    // Given values are checked in both forms, null included; only a left-out key takes its default.
    let base_x = match p.get("baseAlong") {
        None => true,
        Some(Value::String(v)) if v.eq_ignore_ascii_case("x") || v.eq_ignore_ascii_case("y") => v.eq_ignore_ascii_case("x"),
        Some(_) => return Err(bad("shape.arc", "`baseAlong` must be one of x, y")),
    };
    let reference = match p.get("reference") {
        None => 0,
        Some(v) => match (v.as_u64(), v.as_f64()) {
            (Some(n), _) if n <= 8 => n as usize,
            (None, Some(x)) if (0.0..=8.0).contains(&x) && x.fract() == 0.0 => x as usize,
            _ => return Err(bad("shape.arc", "`reference` must be a whole number from 0 to 8")),
        },
    };
    let slope = |default: f64| {
        let (key, lo, hi) = ("slope", -100.0, 100.0);
        let v = number_or(p, key, default, "shape.arc")?;
        if (lo..=hi).contains(&v) { Ok(v) } else { Err(bad("shape.arc", format!("`{key}` must be from {lo} to {hi}, not {v}"))) }
    };
    // The upright path, and the point `rotation` turns it about.
    let (mut path, pivot, slope) = if p.get("lengthX").is_some() || p.get("lengthY").is_some() {
        let anchor = Point::new(f64_req(p, "x", "shape.arc")?, f64_req(p, "y", "shape.arc")?);
        let slope = slope(50.0)?;
        let path = shapes::arc_segment(
            anchor,
            reference,
            number_or(p, "lengthX", 100.0, "shape.arc")?,
            number_or(p, "lengthY", 100.0, "shape.arc")?,
            base_x,
            slope,
            closed,
        );
        (path, anchor, slope)
    } else {
        let a = Point::new(f64_req(p, "x1", "shape.arc")?, f64_req(p, "y1", "shape.arc")?);
        let b = Point::new(f64_req(p, "x2", "shape.arc")?, f64_req(p, "y2", "shape.arc")?);
        let slope = slope(100.0)?;
        (arc_between(a, b, slope, closed, base_x), a, slope)
    };
    s.note_journal("easeEnds", json!(ease_ends));
    if ease_ends {
        ease_arc_ends(&mut path, slope);
    }
    // 0 and whole turns leave the path as it is; quarter turns are exact.
    let bbox_angle = bbox_turn(rotation);
    let path = if bbox_angle == 0.0 {
        path
    } else {
        let c = pivot.to_vec2();
        path.transformed(Affine::translate(c) * craft_geom::rotate_deg(rotation) * Affine::translate(-c))
    };
    if join {
        let sub = path.subpaths.first();
        let (Some(a), Some(b)) = (sub.and_then(|sp| sp.anchors.first()).map(|a| a.p), sub.and_then(|sp| sp.anchors.last()).map(|a| a.p)) else {
            return Err(bad("shape.arc", "`join` needs an open arc"));
        };
        if a.distance(b) < SAME_POINT {
            return Err(bad("shape.arc", "`join` needs an arc with two ends"));
        }
        let ends = join_ends(s, p, a, b, "shape.arc")?;
        if ends.0.is_some() || ends.1.is_some() {
            return joined(s, "Arc", &path, ends, on_plane);
        }
    }
    let fill = if fill_arc { s.paint.fill.clone() } else { vectorcraft_color::Paint::None };
    let look = s.new_art_look(
        fill,
        if s.paint.stroke.is_none() { vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK) } else { s.paint.stroke.clone() },
        s.paint.stroke_width.max(0.1),
    );
    insert_look_turned(s, "Arc", path_kind(path, None), look, None, true, bbox_angle, Placing::ALIGNED)
}

/// The arc of `shape.arc`'s `x1`, `y1`, `x2`, `y2` form, from `a` to `b`. With its base along x
/// and a positive slope it leaves `a` along the x axis ([`shapes::arc`]: convex toward
/// `(b.x, a.y)`, closed through `(a.x, b.y)`); along y it leaves `a` along the y axis, convex
/// toward `(a.x, b.y)` and closed through `(b.x, a.y)`. A negative slope bends either one the
/// other way. Either way it starts at `a` and ends at `b`.
fn arc_between(a: Point, b: Point, slope: f64, closed: bool, base_x: bool) -> PathData {
    if base_x {
        return shapes::arc(a, b, slope, closed, true);
    }
    // The base-X arc from `b` to `a` is the base-Y arc from `a` to `b` run backward.
    let mut path = shapes::arc(b, a, slope, closed, true);
    for sp in &mut path.subpaths {
        sp.reverse();
        if sp.closed {
            // Reversed, the closing corner comes first; start at `a` again.
            sp.anchors.rotate_left(1);
        }
    }
    path
}

/// An open circular arc from `start` to `end` ([`shapes::CircularArc`]): through `through`, or
/// leaving the end `at` names toward `toward`. With `join`, joined to the open paths whose ends
/// its ends lie on ([`super::path::join_arc`]). One undo step, named as an Arc tool drag is.
fn three_point_arc(s: &mut Session, p: &Value) -> Result<Value> {
    three_point_arc_with_join(s, p, false)
}

fn three_point_arc_with_join(s: &mut Session, p: &Value, on_plane: bool) -> Result<Value> {
    const C: &str = "shape.threePointArc";
    let point = |key: &str| finite_numbers::<2>(&p[key]).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, format!("`{key}` must be [x, y]")));
    let (start, end) = (point("start")?, point("end")?);
    let from_end = match p.get("at") {
        None => false,
        Some(Value::String(v)) if v == "start" || v == "end" => v == "end",
        Some(_) => return Err(bad(C, "`at` must be \"start\" or \"end\"")),
    };
    // The arc, and the point it passes through (an anchor of the path, so the path meets it exactly).
    let (arc, via) = match (p.get("through"), p.get("toward")) {
        (Some(_), None) if p.get("at").is_some() => return Err(bad(C, "give `at` only with `toward`")),
        (Some(_), None) => {
            let through = point("through")?;
            (shapes::CircularArc::through(start, end, through), Some(through))
        }
        (None, Some(_)) if from_end => {
            let toward = point("toward")?;
            (shapes::CircularArc::arriving(start, end, end - toward), None)
        }
        (None, Some(_)) => {
            let toward = point("toward")?;
            (shapes::CircularArc::leaving(start, toward - start, end), None)
        }
        _ => return Err(bad(C, "give exactly one of `through` and `toward`")),
    };
    let join = match p.get("join") {
        None => false,
        Some(Value::Bool(on)) => *on,
        Some(_) => return Err(bad(C, "`join` must be true or false")),
    };
    let arc = arc.ok_or_else(|| bad(C, "no arc fits these points: two are the same or all three lie on one line"))?;
    let path = via.map_or_else(|| arc.to_path(), |v| arc.to_path_via(v));
    let ends = if join { open_ends_at(s, start, end)? } else { (None, None) };
    if ends.0.is_some() || ends.1.is_some() {
        let mut out = joined(s, "Arc", &path, ends, on_plane)?;
        measure_arc(&mut out, &arc);
        return Ok(out);
    }
    let look = s.new_art_look(
        vectorcraft_color::Paint::None,
        if s.paint.stroke.is_none() { vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK) } else { s.paint.stroke.clone() },
        s.paint.stroke_width.max(0.1),
    );
    // Not pixel-aligned: the ends stay on the given points.
    let mut out = insert_look_turned(s, "Arc", path_kind(path, None), look, None, true, 0.0, Placing::UNALIGNED)?;
    measure_arc(&mut out, &arc);
    Ok(out)
}

/// Adds the center, radius and sweep of `arc` to the result `out` of a `shape.threePointArc`.
fn measure_arc(out: &mut Value, arc: &shapes::CircularArc) {
    out["cx"] = json!(arc.center.x);
    out["cy"] = json!(arc.center.y);
    out["radius"] = json!(arc.radius);
    out["sweep"] = json!(arc.sweep.to_degrees());
}

/// The grid `paths` (bottom first) as one selected group in the new-art stroke, filled with the
/// current fill when `fill`; a path of several subpaths becomes a compound path of them. The group
/// and its members get the bounding-box angle `bbox_angle` (a grid drawn along a Constrain Angle).
fn grid_group(s: &mut Session, label: &str, (paths, bbox_angle): (Vec<PathData>, f64), fill: bool) -> Result<Value> {
    let parent = s.doc()?.target_parent()?;
    let fill = if fill { s.paint.fill.clone() } else { vectorcraft_color::Paint::None };
    let look = s.new_art_look(fill, s.paint.stroke.clone(), s.paint.stroke_width);
    let id = drawing_into(s, parent, |s, art| {
        s.edit(label, |d, sel| {
            let children = paths
                .into_iter()
                .map(|pd| {
                    let mut n = if pd.subpaths.len() > 1 {
                        let members = pd
                            .subpaths
                            .into_iter()
                            .map(|sp| std::sync::Arc::new(Node::path(d.alloc_id(), PathData::single(sp), Appearance::default())));
                        let children = members.collect();
                        Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero })
                    } else {
                        Node::path(d.alloc_id(), pd, Appearance::default())
                    };
                    look.apply(d, &mut n);
                    look.align(d, &mut n);
                    n.bbox_angle = bbox_angle;
                    std::sync::Arc::new(n)
                })
                .collect();
            let gid = d.alloc_id();
            let mut g = Node::group(gid, children);
            g.bbox_angle = bbox_angle;
            art.store(&mut g);
            d.insert(parent, usize::MAX, g)?;
            sel.set([gid]);
            Ok(gid)
        })
    })?;
    Ok(json!({ "id": id.0 }))
}

/// A grid's divider count `count` (5 when absent; a whole number of 0 or more, so 4.0 gives 4, and
/// anything else, such as null, 2.5, -1 or `"3"`, is an error; at most 999) with its skew `key` in
/// percent (0 when absent). A live call rejects null and values outside ±[`shapes::GRID_SKEW_MAX`].
/// A saved step uses the nearest limit.
fn dividers(p: &Value, count: &str, key: &str, cmd: &str) -> Result<(u32, f64)> {
    let n = count_or(p, count, 5.0, cmd)?;
    let n = super::in_range(n, count, (0.0, 999.0), cmd)? as u32;
    let skew = match super::given(p, key) {
        None => 0.0,
        Some(v) => v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(cmd, format!("`{key}` must be a number")))?,
    };
    Ok((n, super::in_range(skew, key, (-shapes::GRID_SKEW_MAX, shapes::GRID_SKEW_MAX), cmd)?))
}

/// A grid's on/off option `key` (`default` when absent), read by [`switch_or`](super::switch_or).
fn switch(p: &Value, key: &str, default: bool, cmd: &str) -> Result<bool> {
    super::switch_or(p, key, default, cmd)
}

fn rect_grid(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.rectangularGrid";
    let r = rect_of(p, CMD)?;
    let paths =
        shapes::rectangular_grid(r, dividers(p, "rows", "rowSkew", CMD)?, dividers(p, "columns", "columnSkew", CMD)?, switch(p, "frame", true, CMD)?);
    grid_group(s, "Rectangular Grid", turned_grid(p, r, paths, CMD)?, switch(p, "fill", false, CMD)?)
}

fn polar_grid(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "shape.polarGrid";
    let r = rect_of(p, CMD)?;
    let paths = shapes::polar_grid(
        r,
        dividers(p, "concentric", "concentricSkew", CMD)?,
        dividers(p, "radial", "radialSkew", CMD)?,
        switch(p, "compound", false, CMD)?,
    );
    grid_group(s, "Polar Grid", turned_grid(p, r, paths, CMD)?, switch(p, "fill", false, CMD)?)
}

/// A grid's paths in `r` turned by the `rotation` param about the centre of `r` (a grid drawn
/// along a Constrain Angle), and their bounding-box angle; as they are without it or at 0.
fn turned_grid(p: &Value, r: Rect, mut paths: Vec<PathData>, cmd: &str) -> Result<(Vec<PathData>, f64)> {
    let rotation = if p.get("rotation").is_some() { f64_req(p, "rotation", cmd)? } else { 0.0 };
    if !rotation.is_finite() {
        return Err(bad(cmd, "rotation must be finite"));
    }
    if rotation != 0.0 {
        let c = r.center().to_vec2();
        let m = Affine::translate(c) * craft_geom::rotate_deg(rotation) * Affine::translate(-c);
        for path in &mut paths {
            path.transform(m);
        }
    }
    Ok((paths, bbox_turn(rotation)))
}

/// An anchor `{x, y, in?, out?, smooth?}` given to `cmd` (handles `[x, y]`, at the anchor when
/// absent or null): anything malformed fails rather than being left out or replaced by a default,
/// which would change the path's shape.
pub(crate) fn anchor_from_json(v: &Value, cmd: &str) -> Result<Anchor> {
    let coord =
        |key: &str| v.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).ok_or_else(|| bad(cmd, format!("anchor `{key}` must be a number")));
    let p = Point::new(coord("x")?, coord("y")?);
    let handle = |key: &str| match v.get(key).filter(|h| !h.is_null()) {
        None => Ok(p),
        Some(h) => finite_numbers(h).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(cmd, format!("anchor `{key}` must be [x, y]"))),
    };
    let mut anchor = Anchor::with_handles(p, handle("in")?, handle("out")?);
    match v.get("smooth").filter(|b| !b.is_null()) {
        None => {}
        Some(Value::Bool(false)) => anchor.kind = AnchorKind::Corner,
        Some(Value::Bool(true)) => anchor.kind = AnchorKind::Smooth,
        Some(_) => return Err(bad(cmd, "anchor `smooth` must be true or false")),
    }
    Ok(anchor)
}

fn path_create(s: &mut Session, p: &Value) -> Result<Value> {
    // Checked with `d` too, where the path data alone decides whether the path is closed.
    let closed = switch_or(p, "closed", false, "path.create")?;
    let keep_unpainted = switch_or(p, "keepUnpainted", false, "path.create")?;
    let placing = Placing { pen_relation: p.get("penRelation"), ..Placing::given(p, true, "path.create")? };
    let path = if let Some(d) = str_param(p, "d") {
        let bp = vectorcraft_svg::parse_svg_path(d).map_err(|e| bad("path.create", format!("bad path data: {e}")))?;
        PathData::from_bezpath(&bp)
    } else {
        let anchors: Vec<Anchor> = p
            .get("anchors")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("path.create", "missing anchors"))?
            .iter()
            .map(|a| anchor_from_json(a, "path.create"))
            .collect::<Result<_>>()?;
        if anchors.is_empty() {
            return Err(bad("path.create", "need at least one anchor"));
        }
        PathData::single(SubPath::new(anchors, closed))
    };
    let mut look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    // Open paths drawn with a stroke of None would be invisible: mimic Illustrator and keep what the user set.
    let ap = &mut look.appearance;
    if !keep_unpainted && !path.is_closed() && ap.stroke_paint().is_none() && ap.fill_paint().is_none() {
        ap.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    }
    insert_look_turned(s, "Pen", path_kind(path, None), look, None, true, 0.0, placing)
}

/// The layer that holds `container`, the compound path or group that command `cmd`'s `memberOf`
/// names: the new path is drawn there and moved in within one edit. The error of a container that is
/// not one, that is hidden or locked, or that takes no new path ([`refuses_art`]). As in
/// `node.move`, a group on a locked artboard takes a path, and a compound path there takes none.
fn member_layer(d: &Document, container: NodeId, cmd: &str) -> Result<NodeId> {
    let Some(n) = d.node(container) else { return Err(bad(cmd, format!("no compound path or group {}", container.0))) };
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    if !compound && !matches!(n.kind, NodeKind::Group { .. }) {
        return Err(bad(cmd, format!("{} is not a compound path or group", container.0)));
    }
    let hidden_or_locked = |id: &NodeId| d.node(*id).is_none_or(|n| !n.visible || n.locked);
    if d.ancestry(container).unwrap_or_default().iter().any(hidden_or_locked) || (compound && !d.is_editable(container)) {
        return Err(bad(cmd, if compound { "the compound path is hidden or locked" } else { "the group is hidden or locked" }));
    }
    if let Some(why) = refuses_art(d, container, true).filter(|_| !compound) {
        return Err(bad(cmd, why));
    }
    d.layer_containing(container).ok_or_else(|| bad(cmd, format!("{} is not in a layer", container.0)))
}

/// The layer or group that command `cmd`'s `parent` names for its new art, if it names one; it must
/// take new art ([`check_art_parent`]).
pub(super) fn art_parent(s: &Session, p: &Value, cmd: &str) -> Result<Option<NodeId>> {
    let Some(parent) = object_param(p, "parent", cmd)? else { return Ok(None) };
    check_art_parent(&s.doc()?.doc, parent, cmd)?;
    Ok(Some(parent))
}

/// The parameter error of command `cmd` when `parent` does not take new art. It takes some when it is
/// a layer or group that is editable ([`Document::is_editable`]) and that [`refuses_art`] doesn't
/// name.
pub(super) fn check_art_parent(d: &Document, parent: NodeId, cmd: &str) -> Result<()> {
    let Some(n) = d.node(parent) else { return Err(bad(cmd, format!("no layer or group {}", parent.0))) };
    if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) || n.extras().graph.is_some() {
        return Err(bad(cmd, format!("{} is not a layer or group", parent.0)));
    }
    if !d.is_editable(parent) {
        return Err(bad(cmd, "the layer or group is hidden or locked"));
    }
    refuses_art(d, parent, false).map_or(Ok(()), |why| Err(bad(cmd, why)))
}

/// Why the layer or group `parent` takes no new art, whether or not it is editable; `None` when it
/// takes some. Refused are the objects that make what they show from a source of their own (a graph,
/// a tracing, a Shaper group, a Live Paint group, a compound shape, a dimension, a flare and a
/// plug-in's generated art), an Objects on Path group, which would move the object along its path,
/// and every group inside one. With `member_path`, the new art is a path that can become a member of
/// a compound shape, so a compound shape and the groups inside one are not refused.
pub(crate) fn refuses_art(d: &Document, parent: NodeId, member_path: bool) -> Option<String> {
    for n in d.ancestry(parent).unwrap_or_default().into_iter().filter_map(|id| d.node(id)) {
        let what = if n.extras().graph.is_some() {
            "a graph, which draws its art from its data"
        } else if n.extras().shaper.is_some() {
            "a Shaper group, whose contents are made from its source art"
        } else if vectorcraft_tools::builder::is_live_paint(n) {
            "a Live Paint group, which takes paths with Live Paint › Merge"
        } else if n.is_compound_shape() && !member_path {
            "a compound shape, which draws the shapes of its members only"
        } else if super::is_trace_group(n) {
            "an Image Trace object, which draws its art from its source image"
        } else if n.extras().dimension.is_some() {
            "a dimension, which draws its art from what it measures"
        } else if n.extras().flare.is_some() {
            "a flare, which draws its art from its options"
        } else if n.extras().objects_on_path.is_some() {
            "an Objects on Path group, which places its members along its path"
        } else if n.extras().generated.is_some() {
            "a plug-in's generated art, which is drawn from its options"
        } else {
            continue;
        };
        let inside = if n.id == parent { "is" } else { "is inside" };
        return Some(format!("{} {inside} {what}", parent.0));
    }
    None
}

/// New type `kind` on top of the contents of `parent`, whatever the drawing mode, at coordinates of
/// its stored contents; selected.
fn insert_text_into(s: &mut Session, parent: NodeId, kind: NodeKind, look: NewArt, bbox_angle: f64) -> Result<Value> {
    let id = s.edit("Type", |d, sel| {
        let id = d.alloc_id();
        let mut n = Node::new(id, kind);
        look.apply(d, &mut n);
        super::object::align_new_object(d, &mut n);
        n.bbox_angle = bbox_angle;
        let pre = wrap_snapshot(d, &n, &look);
        d.insert(Some(parent), usize::MAX, n)?;
        place_after_wrap(d, pre, id, &look);
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The document before new type `n` goes in, when `look` places gradients on it: text wrap can
/// reflow the type once it is in ([`place_after_wrap`]).
fn wrap_snapshot(d: &vectorcraft_doc::Document, n: &Node, look: &NewArt) -> Option<vectorcraft_doc::Document> {
    (matches!(n.kind, NodeKind::Text(_)) && look.places_gradients()).then(|| d.clone())
}

/// New type `id` just inserted into `d` (`pre`: `d` before, from [`wrap_snapshot`]): text wrap
/// reflows it now, and when that changes its bounds (an Auto Size frame below a wrap object grows),
/// `look`'s gradients are placed on the bounds it ends with. Type inside a blend takes no text wrap,
/// so type that changes is drawn where it is stored.
fn place_after_wrap(d: &mut vectorcraft_doc::Document, pre: Option<vectorcraft_doc::Document>, id: NodeId, look: &NewArt) {
    let Some(pre) = pre else { return };
    let placed_on = d.node(id).and_then(Node::geometric_bounds);
    super::textwrap::refresh(&pre, d);
    if let Some(n) = d.node_mut(id)
        && n.geometric_bounds() != placed_on
    {
        look.place(n);
    }
}

fn text_create(s: &mut Session, p: &Value) -> Result<Value> {
    let parent = art_parent(s, p, "text.create")?;
    let x = f64_req(p, "x", "text.create")?;
    let y = f64_req(p, "y", "text.create")?;
    super::paint::check_keep_model(p, "text.create")?;
    check_switches(p, &["vertical", "placeholder"], "text.create")?;
    super::color_param(p, "color", "text.create")?;
    if let Some(a) = p.get("area") {
        check_numbers(a, &["width", "height"], "text.create")?;
    }
    let text = super::recorded_text(p, "text", "text.create")?.unwrap_or("");
    let mut t = TextObject::point(Point::new(x, y), text, new_type_style(s, p, "text.create")?);
    // Turned about the point (the first baseline's start, an area's top-left corner): type set
    // along a Constrain Angle.
    let rotation = if p.get("rotation").is_some() { f64_req(p, "rotation", "text.create")? } else { 0.0 };
    if !rotation.is_finite() {
        return Err(bad("text.create", "rotation must be finite"));
    }
    if rotation != 0.0 {
        t.xf *= craft_geom::rotate_deg(rotation);
    }
    t.vertical = switch_or(p, "vertical", false, "text.create")?;
    t.para = new_type_para();
    new_type_alignment(s, p, "text.create", &mut t)?;
    if let Some(a) = p.get("area") {
        let w = f64_or(a, "width", 200.0);
        let h = f64_or(a, "height", 100.0);
        t.set_new_frame(shapes::rectangle(Rect::new(0.0, 0.0, w, h)));
        new_area_fit(s, a, "text.create", &mut t)?;
    }
    t.system_layout = s.doc()?.doc.setup.system_layout;
    if bool_or(p, "placeholder", false) {
        super::typemenu::fill_with_placeholder(&mut t);
    } else {
        // Lays the text out (and sizes an Auto Size frame).
        super::typecmd::refresh_bounds(&mut t);
    }
    // New art's fills, strokes and effects (New Art Has Basic Appearance off, or a graphic style
    // picked with nothing selected), with the characters' paint under Override Character Color as
    // graphicStyle.apply gives type; a `color` given keeps the characters' fill.
    let look = s.new_type_look();
    if s.prefs.override_char_color {
        super::style::override_text_chars(&mut t, &look.appearance, p.get("color").and_then(color_value).is_none());
    }
    let made = match parent {
        Some(parent) => insert_text_into(s, parent, NodeKind::Text(Box::new(t)), look, bbox_turn(rotation))?,
        None => insert_look_turned(s, "Type", NodeKind::Text(Box::new(t)), look, None, true, bbox_turn(rotation), Placing::ALIGNED)?,
    };
    let id = made.get("id").and_then(Value::as_u64).map(NodeId);
    let made = super::typecmd::with_bounds(s, id, made);
    let made = super::typecmd::with_overflow(s, id.as_slice(), made);
    with_new_type_font_warnings(s, p, "text.create", id, made)
}

/// The reply `made` of `cmd`, which made type `id` with the params `p`, with the warnings when the
/// type's font or style isn't available. A face from `attrs` or a redefined Normal style is checked
/// too, as one given in `p` is; other type is not checked.
pub(super) fn with_new_type_font_warnings(s: &Session, p: &Value, cmd: &str, id: Option<NodeId>, mut made: Value) -> Result<Value> {
    let face = ["font_family", "font_style"];
    let normal_face = s.doc().is_ok_and(|d| super::textstyles::normal_type_sets(&d.doc, &face));
    let attrs_face = new_type_attrs(p, cmd)?.is_some_and(|m| face.iter().any(|k| m.contains_key(*k)));
    if p.get("font").is_some() || p.get("style").is_some() || normal_face || attrs_face {
        let runs = match id.and_then(|i| s.doc().ok()?.doc.node(i)).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.runs.iter().flat_map(super::fonts::run_fonts).collect(),
            _ => Default::default(),
        };
        super::fonts::warn_set_fonts(&mut made, runs);
    }
    Ok(made)
}

/// The paragraph attributes new type gets (the Type tools, `text.create`): aligned to the start of
/// each paragraph's direction (left, right for Hebrew and Arabic), Japanese punctuation composed
/// with Line-end Punctuation Half Width and Standard burasagari, and Korean words kept whole
/// (Korean Line Break Anywhere off). Imported text keeps its own.
pub(crate) fn new_type_para() -> vectorcraft_doc::ParaStyle {
    vectorcraft_doc::ParaStyle {
        justify: vectorcraft_doc::Justify::Auto,
        mojikumi: vectorcraft_doc::Mojikumi::LineEndHalf,
        burasagari: vectorcraft_doc::Burasagari::Standard,
        korean_line_break_anywhere: false,
        ..Default::default()
    }
}

/// The Character Alignment new type starts with where no Normal style sets it: em box center while
/// the interface is in Japanese, else the Roman baseline.
pub(crate) fn interface_char_align(s: &Session) -> vectorcraft_doc::CharAlign {
    if s.japanese_interface() { vectorcraft_doc::CharAlign::EmBoxCenter } else { vectorcraft_doc::CharAlign::RomanBaseline }
}

/// The language new type starts in where no Normal style sets one: the document's, else that of
/// Preferences › Hyphenation › Default Language; none for the default.
pub(crate) fn new_type_language(s: &Session) -> Option<String> {
    document_language(s).or_else(|| preferred_language(s)).map(str::to_string)
}

/// The document's language as a character stores it; none for the default.
fn document_language(s: &Session) -> Option<&'static str> {
    s.doc().ok().and_then(|d| vectorcraft_doc::setup::char_language(&d.doc.setup.language).ok().flatten())
}

/// Preferences › Hyphenation › Default Language as a character stores it; none for the default.
fn preferred_language(s: &Session) -> Option<&'static str> {
    vectorcraft_doc::setup::char_language(&s.prefs.hyphenation_language).ok().flatten()
}

/// The paragraph alignment, leading model and character alignment new type starts with (`t`'s
/// paragraph and runs): `justify` from `p` (else as [`new_type_para`] left it), `leadingModel`
/// and `charAlign` from `p` (`charAlign` else from its `attrs` or a redefined Normal style that
/// sets it), else em box top to top and em box centre while the interface is in Japanese (#432),
/// else the Roman baseline for both. Noted in the journal, so a
/// replay sets the same whatever the interface; `charAlignFromInterface` of `p` marks a `charAlign`
/// noted that way, which follows a style applied later ([`CharStyle::new_type`]). When it is false,
/// the interface's alignment is the type's own, unless it is the Roman baseline: like any attribute
/// at its default, that follows a style whoever set it.
pub(crate) fn new_type_alignment(s: &mut Session, p: &Value, cmd: &str, t: &mut TextObject) -> Result<()> {
    use vectorcraft_doc::LeadingModel;
    if let Some(j) = super::recorded_text(p, "justify", cmd)? {
        t.para.justify = super::typecmd::justify_param(j).ok_or_else(|| bad(cmd, "justify must be auto|left|center|right|justifyAll"))?;
    }
    let japanese = s.japanese_interface();
    let leading = match crate::cmd::given(p, "leadingModel") {
        Some(v) => match v.as_str() {
            Some("romanBaseline") => LeadingModel::RomanBaseline,
            Some("emBoxTop") => LeadingModel::EmBoxTop,
            _ => return Err(bad(cmd, "`leadingModel` must be \"romanBaseline\" or \"emBoxTop\"")),
        },
        None => {
            let l = if japanese { LeadingModel::EmBoxTop } else { LeadingModel::RomanBaseline };
            s.note_journal("leadingModel", json!(l));
            l
        }
    };
    // `attrs`, or a redefined Normal style, that sets Character Alignment gives it to new type.
    let set = new_type_attrs(p, cmd)?.is_some_and(|a| a.contains_key("charAlign")) || normal_sets_char_align(s);
    let style_align = t.runs.first().map(|r| r.style.char_align).filter(|_| set);
    let given = super::textedit::char_align_param(p, cmd)?;
    let from_interface = switch_or(p, "charAlignFromInterface", given.is_none(), cmd)?;
    let (align, from_interface) = match given.or(style_align) {
        Some(a) => (a, from_interface && given.is_some()),
        None => {
            let a = interface_char_align(s);
            s.note_journal("charAlign", json!(a));
            if japanese {
                s.note_journal("charAlignFromInterface", json!(from_interface));
            }
            (a, from_interface)
        }
    };
    t.para.leading_model = leading;
    for r in &mut t.runs {
        r.style.char_align = align;
        // The Roman baseline is the default, which needs no note.
        r.style.new_type.char_align = Some(align).filter(|a| from_interface && *a != vectorcraft_doc::CharAlign::RomanBaseline);
    }
    Ok(())
}

/// Whether a redefined Normal style sets Character Alignment for new type.
pub(super) fn normal_sets_char_align(s: &Session) -> bool {
    s.doc().is_ok_and(|d| super::textstyles::normal_type_sets(&d.doc, &["charAlign"]))
}

/// The fit new area type `t` gets: `fit`/`fitMinPercent` from `p` (as `text.areaOptions` takes
/// them, `block` turning Dynamic Text on), else Auto Size when the "Auto Size New Area Type"
/// preference is on; and Block's `wordGap` and `lineGap`.
pub(crate) fn new_area_fit(s: &Session, p: &Value, c: &str, t: &mut TextObject) -> Result<()> {
    let default = if s.prefs.auto_size_area_type { vectorcraft_doc::AreaFit::AutoHeight } else { vectorcraft_doc::AreaFit::None };
    let (word_gap, line_gap) = super::typecmd::block_gaps(p, c)?;
    (t.area.fit, t.dynamic_text) = super::typecmd::fit_param(p, default, false, c)?.unwrap_or((default, false));
    t.area.word_gap = word_gap.unwrap_or(t.area.word_gap);
    t.area.line_gap = line_gap.unwrap_or(t.area.line_gap);
    Ok(())
}

/// The character style attributes `attrs` of `p`, which the Type tools fill with the settings chosen
/// with no type selected ([`crate::DocState::new_type_attrs`]).
fn new_type_attrs<'a>(p: &'a Value, cmd: &str) -> Result<Option<&'a serde_json::Map<String, Value>>> {
    match crate::cmd::given(p, "attrs") {
        None => Ok(None),
        Some(Value::Object(m)) => Ok(Some(m)),
        Some(_) => Err(bad(cmd, "attrs must be an object")),
    }
}

/// The character style new type gets: `size`, `font`, `style` and `color` from `p` (an RGB
/// `color` in a CMYK document as [`super::paint::new_color`] stores it), else the character style
/// attributes `attrs` of `p`, else the Normal styles' ([`super::textstyles::normal_char_style`]: the
/// default font, size and black fill unless redefined; never the current fill, #7975), in the
/// language `attrs` gives, else the styles', else the document's. A `size` outside
/// [`super::typecmd::TYPE_SIZES`] is an error.
pub(crate) fn new_type_style(s: &Session, p: &Value, cmd: &str) -> Result<CharStyle> {
    let mut style = s.doc().map_or_else(|_| CharStyle::default(), |d| super::textstyles::normal_char_style(&d.doc));
    // A saved step with a size of another type plays with the size new type has.
    if !super::is_reading_saved_step() {
        check_numbers(p, &["size"], cmd)?;
    }
    let (family, face) = (super::recorded_text(p, "font", cmd)?, super::recorded_text(p, "style", cmd)?);
    let attrs = new_type_attrs(p, cmd)?;
    if let Some(attrs) = attrs {
        let st = s.doc()?;
        // The settings chosen for new type passed the checks as they were chosen, and can hold an
        // OpenType feature tag that a file gave [Normal Character Style].
        let mut kept = super::textstyles::char_attrs(&style);
        kept.extend(st.new_type_attrs.iter().map(|(k, v)| (k.clone(), v.clone())));
        style = super::textstyles::with_checked_char_attrs(&st.doc, &style, attrs, &kept, cmd)?;
    }
    if let Some(sz) = p.get("size").and_then(Value::as_f64) {
        style.size = super::typecmd::given_type_size(sz, cmd)?;
    }
    if family.is_some() || face.is_some() {
        // A face given to the command takes its own version and axis settings, as a font change
        // does, not those `attrs` or [Normal Character Style] gave another face.
        style.font_version = None;
        style.font_postscript = None;
        style.font_axes.clear();
    }
    if let Some(f) = family {
        style.font_family = f.to_string();
        // A family alone starts in Regular, whatever style `attrs` or [Normal Character Style] has.
        style.font_style = CharStyle::default().font_style;
    }
    if let Some(f) = face {
        style.font_style = f.to_string();
    } else if family.is_some() {
        // A family without a Regular (#4128): its closest style, as text.setRangeStyle takes.
        super::textedit::fit_font_style(&mut style);
    }
    style.fill = match p.get("color").and_then(color_value) {
        Some(c) => vectorcraft_color::Paint::solid(super::paint::new_color(s, p, c)),
        None => style.fill,
    };
    // In the language `attrs` or a redefined Normal style gives, the default one (a null `language`)
    // too when it is that of `attrs` or the paragraph style, else in [`new_type_language`]. Type
    // already in a document keeps its own. The preference's language follows a style applied later.
    let given = attrs.is_some_and(|a| a.contains_key("language")) || s.doc().is_ok_and(|d| super::textstyles::normal_para_sets(&d.doc, "language"));
    if style.language.is_none() && !given {
        style.language = new_type_language(s);
        style.new_type.language = preferred_language(s).filter(|_| document_language(s).is_none());
    }
    Ok(style)
}
