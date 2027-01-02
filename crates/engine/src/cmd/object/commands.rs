use super::align::{align, can_distribute, can_push_together, distribute, distribute_spacing, push_together};
use super::arrange::{Arrange, arrange, exit_isolation, group, hide, isolate, lock, new_group, send_to_current_layer, show_all, ungroup, unlock_all};
use super::bounds::set_bounds;
use super::compound::{can_edit_clip, can_make_clip, clip_edit, clip_make, clip_release, compound_make, compound_release};
use super::length::set_length;
use super::pixelgrid::set_pixel_aligned;
use super::props::set_props;
use super::shape::{expand_shape, set_live_shape};
use super::transform::{can_transform_again, move_cmd, nudge, reflect, rotate, scale, shear, transform, transform_again};
use super::{CommandSpec, cmd, has_doc, has_selection, has_selection_or_guides};
use crate::Session;
use crate::cmd::edit::no_symbol_part;
use crate::cmd::has_selected_member_or_guide;

fn has_object_selection(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    no_symbol_part(s)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.transform",
            "Transform",
            [],
            None,
            "{matrix: [a,b,c,d,e,f], copy?: bool, ids? (an object listed twice transforms once, or with copy is copied twice; one listed with an object that holds it transforms, or is copied, only with that object), drawn?: bool (false; true: the matrix transforms the objects where the canvas shows them, which differs from where they are stored inside a blend key that the blend turns along its spine; the key keeps that turn unless the spine turns where the key is), strokes?: bool, symbolArtStrokes?: bool (with strokes, symbol instances scale the strokes in their art too; default: prefs scaleSymbolArtStrokes), repeaterExtent?: bool (a stretch, along two perpendicular axes by positive factors without a turn, skew or reflection, resizes only the boundary of a Repeater with Grid geometry and no template: its copies and its own strokes and effects keep their size, more or fewer copies fit, and Fixed Tile Count fits the steps to the new boundary; a stretch past the layout work limit is refused; a stretch that scales a Repeat scales the Repeaters in the art it repeats whole, whatever this says; default: each Repeater's own resizeChangesCount), repeaterExtentDefault?: bool (what a stretch does to a Repeater saved before resizeChangesCount existed, which keeps the value as its own; without repeaterExtent; default: prefs repeaterResizeChangesCount; a saved step without it scales such a Repeater whole), corners?: bool, typeAreas?: bool, anchors?: bool, objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), releaseOutside?: bool, interpolate?: bool (with anchors and a matrix that only moves them: the handles of each segment with one moved end are re-mapped, as path.moveAnchors's; default: prefs interpolateControlPoints), drawBehind?: bool (with copy: in Draw Behind, view.drawMode, each copy goes directly below its original instead of above it, as the Selection and Direct Selection tools' Alt-drags send; default false), guideBox?: bool (as object.rotate's), guideLines?: bool (as object.rotate's), keepBoxAngle?: bool (a shear keeps the bounding boxes' angles instead of turning them with the sheared axes, as the Selection, Free Transform and Shear tools' shear drags and object.shear send; default false), keyObjectEach?: bool (without ids or copy, when transforming objects with two or more outermost whole objects selected, no selected ruler guides, and a key object with bounds among those objects, select.key: the key object takes the matrix, and each other selected object scales, turns, slants or reflects as much about the center of its own bounding box, as the Selection, Rotate, Scale, Shear and Reflect tools' drags send while object.transformEachByKey is on; a matrix that only moves them moves them all; ignored for any other selection; default false)} apply an affine to the selection (or ids); anchors (without ids or copy): paths with anchors selected with Direct Selection have only those anchors and their handles transformed, as the Transform tools and object.move/rotate/scale/reflect/shear do (default: the whole objects), and a matrix that only moves them moves the uncut corners of a path with rounded Live Corners, which is cut again at its radii; strokes/corners: Scale Strokes & Effects / Scale Corners (default: the preferences); typeAreas: area type among them (not type inside a group) reshapes its frame by the matrix and its text reflows at its size, as a bounding-box handle drag does (default: the type transforms too); releaseOutside (without copy or anchors): a Shaper Group's original shape that ends wholly outside the bounds the group's original shapes had before takes shaper.releaseSource in the same undo step, named Remove from Shaper Group, as the Selection tool's moves in Construction mode do; when that is refused, the shape is moved and stays in the group, and the reply's `warning` gives the reason; `warning` also names objects that lost text wrap options because wrapping text around them would take too much work; moving an on-canvas object completely outside the drawing area is an error",
            has_doc,
            transform
        ),
        cmd!(
            "object.move",
            "Move…",
            ["Object", "Transform"],
            Some("Cmd+Shift+M"),
            "{ids?: [id…] (selected first; default: the selection), dx, dy, drawn?: bool (false; true: as in object.transform), copy?, objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size), interpolate?: bool (as path.moveAnchors's; default: prefs interpolateControlPoints)}. With anchors selected with Direct Selection (and no copy), only those anchors and their handles transform, about the centre of their own box. On a path with rounded Live Corners, the uncut corner of each selected anchor moves by (dx, dy) and is cut again at its radius. Moving an on-canvas object completely outside the drawing area is an error.",
            has_selection_or_guides,
            move_cmd
        ),
        cmd!(
            "object.rotate",
            "Rotate…",
            ["Object", "Transform"],
            None,
            "{ids?: [id…] (selected first; default: the selection), angle: deg (counter-clockwise; without absolute, a multiple of 360 turns nothing and, without copy, records no undo step), absolute?: bool (angle is the bounding box's new angle, not an amount, and a multiple of 360 is 0; a box that stands at the angle already turns by nothing), drawn?: bool (false; true: the box, its angle and origin are those of the objects where the canvas shows them, as in object.transform), origin?: [x,y] (default: the bounding box centre, or the pivot), originRel?: [rx,ry]|[rx,ry,dx,dy] (without origin: pivot relative to the target's oriented bounding-box centre in fractions of its width and height, plus dx and dy in points along the box's axes, each a number or null; Action Studio records a number for a pivot beside a line, along the axis on which the line has no size, and it counts from the line without its stroke and effects), pivot?: \"shape\"|\"page\"|\"box\" (without origin; shape, the default: a single live rectangle, ellipse, polygon or star turns about the center it was drawn about, where its center point is drawn, and anything else about the bounding box centre; page: as shape, but anything else turns about the centre of its bounds square to the page; box: the bounding box centre; a saved step without pivot, recorded before it, turns about the bounding box centre), copy?, objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size), guideBox?: bool (default true: the guide paths made from ruler guides get their boxes turned with them, and the journal notes it whatever is selected; false, and a saved step without it, leave their boxes square to the page), guideLines?: bool (default true: a ruler guide turned to an angle other than a multiple of 90° stays a ruler guide at that angle, running edge to edge, and the journal notes it whatever is selected; false, and a saved step without it, make it a guide path, except an angled artboard guide that misses its artboard or touches only one of its corners, which stays a ruler guide)} → {ids}. With anchors selected with Direct Selection (and no copy), only those anchors and their handles transform, about the centre of their own box. Selected ruler guides that can be edited rotate too (without ids), each as the line view.guides.release makes of it, and the default origin is the center of the objects' box and those lines together (an angled artboard guide that touches only one corner of its artboard adds that corner, though view.guides.release leaves it a ruler guide): a guide that ends up vertical or horizontal stays a ruler guide, and one at any other angle stays a ruler guide at that angle, running edge to edge (with guideLines false, a selected guide path along its line, its bounding box at the angle turned, which absolute then reads; see guideBox). absolute with only ruler guides selected is an error.",
            has_selection_or_guides,
            rotate
        ),
        cmd!(
            "object.scale",
            "Scale…",
            ["Object", "Transform"],
            None,
            "{ids?: [id…] (selected first; default: the selection), sx: % (horizontal), sy?: % (vertical), drawn?: bool (false; true: as in object.rotate), origin?: [x,y] (a page point), basis?: \"page\"|\"box\" (page, the default: sx and sy follow the page's axes; box: the width and height of the bounding box, turned with rotated objects until Reset Bounding Box, but still the page's axes for anchors that transform alone), pivot?: \"page\"|\"box\" (without origin, the center to scale about: that of anchors that transform alone, else as named; page: of the bounds square to the page; box: of the bounding box; default: the one basis names; a saved step without pivot, recorded before it, takes box, or with anchors selected and no copy the center of the anchors and the objects selected whole), copy?, strokes?: bool (Scale Strokes & Effects: stroke weights, dashes and effect distances scale; off keeps them, type strokes included), symbolArtStrokes?: bool (with strokes, symbol instances scale the strokes in their art too; default: prefs scaleSymbolArtStrokes), repeaterExtent?, repeaterExtentDefault?: bool (as object.transform's), corners?: bool (Scale Corners: live corner radii scale), objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size), guideBox?: bool (default true: the guide paths made from ruler guides get their boxes turned with them, and the journal notes it whatever is selected; false, and a saved step without it, leave their boxes square to the page), guideLines?: bool (default true: a ruler guide turned to an angle other than a multiple of 90° stays a ruler guide at that angle, running edge to edge, and the journal notes it whatever is selected; false, and a saved step without it, make it a guide path, except an angled artboard guide that misses its artboard or touches only one of its corners, which stays a ruler guide)} (strokes/corners default to the preferences). With anchors selected with Direct Selection (no copy, and objects not false), only those anchors and their handles transform, about the centre of their own box.",
            has_selection,
            scale
        ),
        cmd!(
            "object.reflect",
            "Reflect…",
            ["Object", "Transform"],
            None,
            "{ids?: [id…] (selected first; default: the selection), axis: \"vertical\"|\"horizontal\"|deg (the mirror line, counter-clockwise from horizontal; 0: horizontal; omitted: vertical; deg is always a line on the page), drawn?: bool (false; true: as in object.rotate), origin?, basis?: \"page\"|\"box\" (page, the default: a named axis is the page's; box: it is the bounding box's, turned with rotated objects until Reset Bounding Box, but still the page's for anchors that transform alone), pivot?: \"page\"|\"box\" (without origin, the center the axis runs through: that of anchors that transform alone, else as named; page: of the bounds square to the page; box: of the bounding box; default: the one basis names; a saved step without pivot, recorded before it, takes box, or with anchors selected and no copy the center of the anchors and the objects selected whole), copy?, objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size), guideBox?: bool (default true: the guide paths made from ruler guides get their boxes turned with them, and the journal notes it whatever is selected; false, and a saved step without it, leave their boxes square to the page), guideLines?: bool (default true: a ruler guide turned to an angle other than a multiple of 90° stays a ruler guide at that angle, running edge to edge, and the journal notes it whatever is selected; false, and a saved step without it, make it a guide path, except an angled artboard guide that misses its artboard or touches only one of its corners, which stays a ruler guide)}. With anchors selected with Direct Selection (no copy, and objects not false), only those anchors and their handles transform, about the centre of their own box.",
            has_selection,
            reflect
        ),
        cmd!(
            "object.shear",
            "Shear…",
            ["Object", "Transform"],
            None,
            "{ids?: [id…] (selected first; default: the selection), angle: deg (-359 to 359, sheared by its tangent, so 120 slants as -60; 0 and ±180 have no slant and, without copy, change nothing; ±90 and ±270 are an error; positive turns the vertical edges clockwise with the horizontal axis, the top to the right; the horizontal edges clockwise with the vertical axis, the right side down), axis?: \"horizontal\"|\"vertical\"|deg (the line the art slides along, counter-clockwise from horizontal on the page, -359 to 359; 0: horizontal, 90: vertical; omitted: horizontal), drawn?: bool (false; true: as in object.rotate), origin?, pivot?: \"box\"|\"page\" (without origin, the center that stays in place: that of anchors that transform alone, else as named; box, the default: of the bounding box; page: of the bounds square to the page), copy?, objects?: bool (Transform Objects, default true; false: the art stays and, with patterns, only its pattern tiles transform), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size), guideBox?: bool (default true: the guide paths made from ruler guides get their boxes turned with them, and the journal notes it whatever is selected; false, and a saved step without it, leave their boxes square to the page), guideLines?: bool (default true: a ruler guide turned to an angle other than a multiple of 90° stays a ruler guide at that angle, running edge to edge, and the journal notes it whatever is selected; false, and a saved step without it, make it a guide path, except an angled artboard guide that misses its artboard or touches only one of its corners, which stays a ruler guide), keepBoxAngle?: bool (default true, and the journal notes it; false, and a saved step without it, turn the bounding boxes with the sheared axes as earlier versions did)}. With anchors selected with Direct Selection (and no copy), only those anchors and their handles transform, about the centre of their own box.",
            has_selection,
            shear
        ),
        cmd!(
            "object.transformAgain",
            "Transform Again",
            ["Object", "Transform"],
            Some("Cmd+D"),
            "{copy?, drawn?: bool (as object.transform's; default: the value the transform it repeats used), strokes?, symbolArtStrokes?: bool (as object.scale takes it, default: the recorded choice; a saved step without it leaves the art strokes alone), repeaterExtent?: bool (as object.transform's; default: the value given to the transform it repeats, else each Repeater's own resizeChangesCount; a saved step without it follows each Repeater's own option), repeaterExtentDefault?: bool (as object.transform's), objects?: bool (as object.transform's; default: the value the transform it repeats used), corners?, patterns?, typeAreas?, interpolate?: bool (as object.transform's; default: the value the transform it repeats used, else object.transform's default), guideBox?: bool (as object.rotate's when it repeats a transform kept as a matrix; default: the value the transform it repeats used; a saved step without it leaves the boxes square; repeating Transform Each or a perspective transform leaves selected ruler guides unchanged and notes no guideBox value), guideLines?: bool (the same, as object.rotate's; a saved step without it makes guide paths), keyObjectEach?: bool (as object.transform's, when it repeats a transform kept as a matrix; default: what the transform it repeats did), onePlane?: bool (as perspective.transform's, after a perspective move or scale only; default: the value the transform it repeats used), skipPastHorizon?: bool (as perspective.move's, after a perspective move or scale only), artboards?: bool (true: repeats the last artboard move or copy, an error when another transform came after it; false: repeats the last transform of objects; default: whichever came last; a saved step without it acts as false), lockedAndHidden?: bool (as artboard.move's, when it repeats that; default: the value the move used), inBatch?: bool (as a step of command.batch or an action, default true: repeats the last transform that the steps before it made, if any; false: the last transform before the batch; true outside one is an error; the journal notes false for a repeat run in an open preview)} the last transform's matrix on the selection (after a nudge, selected ruler guides repeat its step along the page axes; after a perspective move or scale: that plane-space transform, with none of the other params; after artboard.move or artboard.duplicate: moves the same artboards again by the same distance, or copies the copies, with or without a selection and with only copy, patterns and lockedAndHidden of the other params, and replies as artboard.move does)",
            can_transform_again,
            transform_again
        ),
        cmd!(
            "object.nudge",
            "Nudge",
            [],
            None,
            "{dx: -1|0|1, dy: -1|0|1, drawn?: bool (true: objects move as in object.transform; defaults to true with a nonempty with list and false otherwise; selected anchors always move by the step on the canvas), big?: bool (×10), fine?: bool (÷10; with big, one increment), gridDelta?: [dx, dy] (resolved page displacement of an artwork nudge to the grid; everything selected moves by it, ruler guides too), copy?: bool, patterns?: bool (Transform Patterns: pattern fills and strokes transform with the objects that move whole; default: prefs transformPatternTiles), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size; incompatible with meshPoints), objects?: bool (Transform Objects, as object.move), interpolate?: bool (as path.moveAnchors's; default: prefs interpolateControlPoints), with?: [{id, anchors: [[subpath, anchor]…], segments?: [[subpath, segment]…], splits?: [[subpath, segment, x, y]…], onEdges?: [[subpath, anchor, edgeId, edgeSubpath, segment]…], select?: bool (true), outline?: bool (false)}] (with anchors or objects selected, and not with copy or typeAreas unless anchors are selected: anchors of other paths that move too, as path.moveAnchors takes them; an empty list is the same as omitting with; a path with a selected curved segment keeps its segments selected instead of the anchors, and one whose two ends are listed moves instead of bending; segments: curved segments that bend as a selected one does and are not selected, and with them anchors can be left out; splits and onEdges as in path.moveAnchors), meshPoints?: [{id, index | points: [index…]}…] (mesh and envelope points that move by the step while the other points of those objects stay, as path.moveAnchors takes them; not with copy unless anchors are selected)} arrow-key nudge by the keyboard increment (the selected anchors (a selected curved segment bends instead: its anchors stay and its handles keep their directions while its middle moves by the step), else objects, along the x and y axes turned by the constrainAngle preference; ruler guides selected with them, or alone, along the page axes)",
            has_selection_or_guides,
            nudge
        ),
        cmd!(
            "object.arrange.bringToFront",
            "Bring to Front",
            ["Object", "Arrange"],
            Some("Cmd+Shift+]"),
            "{ids?: [id…] (selected first; default: the selection)}",
            has_object_selection,
            |s, _| arrange(s, Arrange::Front)
        ),
        cmd!(
            "object.arrange.bringForward",
            "Bring Forward",
            ["Object", "Arrange"],
            Some("Cmd+]"),
            "{ids?: [id…] (selected first; default: the selection)}",
            has_object_selection,
            |s, _| arrange(s, Arrange::Forward)
        ),
        cmd!(
            "object.arrange.sendBackward",
            "Send Backward",
            ["Object", "Arrange"],
            Some("Cmd+["),
            "{ids?: [id…] (selected first; default: the selection)}",
            has_object_selection,
            |s, _| arrange(s, Arrange::Backward)
        ),
        cmd!(
            "object.arrange.sendToBack",
            "Send to Back",
            ["Object", "Arrange"],
            Some("Cmd+Shift+["),
            "{ids?: [id…] (selected first; default: the selection)}",
            has_object_selection,
            |s, _| arrange(s, Arrange::Back)
        ),
        cmd!(
            "object.arrange.sendToCurrentLayer",
            "Send to Current Layer",
            ["Object", "Arrange"],
            None,
            "{ids?: [id…] (selected first; default: the selection)} → null, or {warning, warningDetails} (objects that left a live object lost text wrap options because wrapping text around them would take too much work)",
            has_object_selection,
            send_to_current_layer
        ),
        cmd!(
            "object.group",
            "Group",
            ["Object"],
            Some("Cmd+G"),
            "{ids?: [id…] (selected first; default: the selection)} → {id, warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}. A clipping path grouped with all the art it clips goes on clipping it: the new group is a clip group, or holds one when other objects are grouped too",
            has_object_selection,
            group
        ),
        cmd!(
            "object.newGroup",
            "Group",
            [],
            None,
            "{parent?: layer or group id (default: the current layer; refused: a Shaper or Live Paint group, a compound shape, an Image Trace object, a dimension, a flare, an Objects on Path group and a plug-in's generated art, and a group inside one or inside a graph), index?: n (0 = bottom; default: on top), compound?: bool (default false; true: an empty compound path instead of a group)} → {id}: an empty group or compound path in a shown, unlocked layer or group; an omitted key takes its default; null is refused for parent, index and compound; the selection stays as it is",
            has_doc,
            new_group
        ),
        cmd!(
            "object.ungroup",
            "Ungroup",
            ["Object"],
            Some("Cmd+Shift+G"),
            "{ids?: [id…] (selected first; default: the selection), includeClipGroups?: bool (default: the opposite of the ungroupKeepsClippingMasks preference; false: outermost selected clip groups and groups used as clipping paths stay whole and selected, and when the outermost selected objects hold no other group, nothing changes and the reply carries a warning)} Ungroup takes apart only the outermost selected objects: an object selected inside a selected group is not taken apart on its own, and stays selected only when it is a direct member of a group that Ungroup takes apart. The shown members take the text wrap options of the group when it has some; in a clip group, the clipping path does and the art it clipped has none",
            has_object_selection,
            ungroup
        ),
        cmd!(
            "object.lock",
            "Selection",
            ["Object", "Lock"],
            Some("Cmd+2"),
            "{ids?: [id…] (selected first; default: the selection, selected ruler guides included; in isolation mode, only the objects inside the isolated object)}",
            has_selected_member_or_guide,
            lock
        ),
        cmd!(
            "object.unlockAll",
            "Unlock All",
            ["Object"],
            Some("Cmd+Alt+2"),
            "{scope?: \"document\"|\"group\" (default document, which in isolation mode is the isolated object; group: only the objects inside the groups that hold the selected objects, a selected group holding its own; the in-window menu item chosen with Shift+Alt)} unlock the locked objects and select them; document scope outside isolation mode also unlocks ruler guides locked on their own → {count}",
            has_doc,
            unlock_all
        ),
        cmd!(
            "object.hide",
            "Selection",
            ["Object", "Hide"],
            Some("Cmd+3"),
            "{ids?: [id…] (selected first; default: the selection, selected ruler guides included; in isolation mode, only the objects inside the isolated object)}",
            has_selected_member_or_guide,
            hide
        ),
        cmd!(
            "object.showAll",
            "Show All",
            ["Object"],
            Some("Cmd+Alt+3"),
            "{scope?: \"document\"|\"group\" (default document, which in isolation mode is the isolated object; group: only the objects inside the groups that hold the selected objects, a selected group holding its own; the in-window menu item chosen with Shift+Alt)} show the hidden objects and select them; document scope outside isolation mode also shows ruler guides hidden on their own → {count}",
            has_doc,
            show_all
        ),
        cmd!(
            "object.compoundPath.make",
            "Make",
            ["Object", "Compound Path"],
            Some("Cmd+8"),
            "{ids?: [id…] (selected first; default: the selection)} make one compound path of the selected paths, with the backmost object's paint and transparency (opacity, blend mode, Isolate Blending, Knockout Group, Knockout Shape and opacity mask); a selected group's transparency applies to the backmost path in it, with the two opacities multiplied; it is even-odd when every path is, and otherwise non-zero, with closed paths reversed where they need to be to cut holes: one in an area that others fill runs opposite to them, and those that cross run opposite to the backmost of them; an open path and one that overlaps nothing keep their direction, and the paths of a non-zero compound path turn together → {id, warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            has_selection,
            compound_make
        ),
        cmd!(
            "object.compoundPath.release",
            "Release",
            ["Object", "Compound Path"],
            Some("Cmd+Alt+Shift+8"),
            "{ids?: [id…] (selected first; default: the selection)} release the selected compound paths into their paths, each with the compound path's paint, fill rule and transparency (opacity, blend mode, Isolate Blending, Knockout Group, Knockout Shape and opacity mask; a path keeps its own opacity mask when the compound path has none); a path of several subpaths (an SVG `d` with several `M`s) splits into one path per subpath; an error when the copies of the opacity mask for the paths would hold more than 250,000 objects → null, or {warning, warningDetails} (objects lost text wrap options because wrapping text around them would take too much work)",
            has_selection,
            compound_release
        ),
        cmd!(
            "object.clippingMask.make",
            "Make",
            ["Object", "Clipping Mask"],
            Some("Cmd+7"),
            "{ids?: [id…] (selected first; default: the selection)} the topmost selected object (a path, compound path, text, or plain group of those; paths, compound paths and text lose their paint, and a group keeps its own appearance while its members lose their paint) clips the others: compound holes, even-odd fills and glyph outlines clip as drawn, and a group clips where all of its visible members overlap. Paint given to a path, compound path or text clipping path later (paint commands with its id) shows: its fill behind the clipped art, its stroke over it. The clipping path stays on top of the clip group and goes on clipping wherever it is moved within it; deleting it or moving it out releases the clip → {id (of the clip group), warning? (objects that left a live object lost text wrap options because wrapping text around them would take too much work)}",
            can_make_clip,
            clip_make
        ),
        cmd!(
            "object.clippingMask.release",
            "Release",
            ["Object", "Clipping Mask"],
            Some("Cmd+Alt+7"),
            "{ids?: [id…] (selected first; default: the selection)} a selected clip group made by Make is taken apart: its members take its place and are selected along with any unrelated selected objects, the clipping path on top of the art it clipped. Other clip groups (made another way, or hidden or with transparency settings, an appearance, an opacity mask or another setting such as a text wrap of their own) become plain groups. The clipping path keeps its current paint: paths, compound paths and text have none unless painted after Make, while a group may retain its own appearance from before Make → null, or {warning, warningDetails} (objects lost text wrap options because wrapping text around them would take too much work)",
            has_selection,
            clip_release
        ),
        cmd!(
            "object.clippingMask.editContents",
            "Edit Contents",
            ["Object", "Clipping Mask"],
            None,
            "{} select the clipped art of each selected clip group, or of the nearest clip group holding a selected object; art the selection filters leave out, such as locked guides, is skipped, and an error is returned when nothing is left to select → {count}",
            |s| can_edit_clip(s, false),
            |s, _| clip_edit(s, false)
        ),
        cmd!(
            "object.clippingMask.editMask",
            "Edit Clipping Path",
            ["Object", "Clipping Mask"],
            None,
            "{} select the clipping path of each selected clip group, or of the nearest clip group holding a selected object; a path the selection filters leave out, such as a locked guide, is skipped, and an error is returned when nothing is left to select → {count}",
            |s| can_edit_clip(s, true),
            |s, _| clip_edit(s, true)
        ),
        cmd!(
            "object.isolate",
            "Enter Isolation Mode",
            [],
            None,
            "{id?} isolate a group, a layer or a single object (default: the first selected object; with nothing selected, the active layer when the isolateActiveLayerWhenNothingSelected preference is on, the document has more than one layer and no isolation mode is active); type, a ruler guide, a hidden or locked object, an object in a hidden or locked group or layer, and a guide path while Lock Guides is on are refused, and so is every object while an opacity mask is edited → null, or {warning, warningDetails} (a Live Paint group that isolation mode left and that took the paths drawn in it lost its text wrap options because wrapping text around it would take too much work)",
            crate::cmd::maskedit::outside_mask_editing,
            isolate
        ),
        cmd!(
            "object.exitIsolation",
            "Exit Isolation Mode",
            [],
            None,
            "{all?: bool (default false)} leave isolation mode; from an isolated sublayer, go up one level to its parent layer instead (the next call goes up again), unless all is true or the parent layer is hidden or locked; no undo step for the move up; while a symbol is edited, a group isolated in its art goes back to the symbol's layer first, with or without all; leaving an isolated Live Paint group adds the paths, compound paths and groups of them drawn in it (shown and unlocked with everything in them) to the group as livePaint.merge does, in one undo step, and leaves type, images and other objects in it as they are; object.isolate on a level outside the group does the same. Leaving a Live Paint group drawn in another isolated Live Paint group, and that group too, does this for each, innermost first, one undo step each → null, or {warning, warningDetails} (a Live Paint group that took paths lost its text wrap options because wrapping text around it would take too much work)",
            has_doc,
            exit_isolation
        ),
        cmd!(
            "object.setProps",
            "Object Properties",
            [],
            None,
            "{ids?|id?, name?, visible?, locked? (visible: false or locked: true deselects every selected object hidden or locked after the call, the key object included), opacity?: 0..100, blend?: \"Multiply\"…, isolate?, knockout?: \"on\"|\"off\"|\"neutral\"|bool (true = on, false = neutral), knockoutShape?: bool, data?: {key: \"value\" | null (removes it)} (the object's own data, SVG data-* attributes: {pivot: \"100,180\"} is data-pivot; document.node → attrs.data)}. On a path directly in a graph series, the graph also stores the object's opacity and blend mode, and on a series group the group's opacity, blend mode, isolate, knockout and knockoutShape (exceptions: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring, the graph stores that object's opacity and blend mode for every label or line of its kind. A path directly in a Live Paint group can't take the name Face or Edge, which name the group's faces and edges, unless it has it already",
            has_doc,
            set_props
        ),
        cmd!(
            "object.align",
            "Align",
            ["Window", "Align"],
            None,
            "{horizontal?: \"left\"|\"center\"|\"right\"|\"outsideLeft\"|\"outsideRight\", vertical?: \"top\"|\"center\"|\"bottom\"|\"outsideTop\"|\"outsideBottom\" (the outside edges put each object against the reference from outside: outsideLeft puts its right edge on the reference's left edge, outsideRight its left edge on the reference's right edge, outsideTop its bottom edge on the reference's top edge, outsideBottom its top edge on the reference's bottom edge; anchor points, and the ruler guides that the other values move, have no size and go to that reference edge), to?: \"selection\"|\"artboard\"|\"key\"|\"auto\" (\"auto\": resolve at each call from the current selection: the key object, key anchor or key guide while set, else the artboard for exactly one selected object without selected anchors, else the selection; default: the key object when the selection has one, select.key, else the selection; a key guide, select.key {guide}, stays put and the objects line up on its line: a vertical guide sets where left, center and right go and vertical alignment leaves them, a horizontal one the other way round; aligning to the key, the other selected ruler guides move too: a vertical guide to the key's left edge, center or right edge, a horizontal one to its top, center or bottom; aligning to the artboard moves selected guides to its edges too (#3463), and with only guides selected aligning to the selection moves them to their collective bounds, the vertical guides within the span of the vertical ones and the horizontal guides within the span of the horizontal ones), artboard?: index (0-based; with to: \"artboard\", or \"auto\" choosing the artboard, the artboard to align to; the app passes the active one; default: the artboard under the center of the selection, else the first), bounds?: \"preview\"|\"geometric\" (default: the Use Preview Bounds preference; preview bounds take in strokes, geometry effects, projected 3D art and the reach of shadows, glows and blurs; type measured by Align to Glyph Bounds keeps its glyph ink), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles)} With anchor points selected (Direct Selection), the points align instead: to their own bounds, to the artboard (#1180), or, aligning to the key, to the key object's edges or center, or to the key anchor (select.key {id, anchor}); the key object or key anchor stays put, the key object with all its points; pixel snapping can move a key anchor when alignment makes its segment horizontal or vertical. Align by Optical Center (prefs alignOpticalCenters) uses painted outlines and glyphs for object centers, with bounds centers as fallback. Text with an inline graphic, an image glyph or a color glyph uses the fallback. A closed stroke-only shape with a brush uses its enclosed area when the stroke draws and falls back to its bounds center when the stroke leaves no paint. Calligraphic and bristle brushes and unresolved brush names use the stroke paint, and art, scatter, and pattern brushes use their artwork's paint. A scatter brush contributes no paint when its artwork has no geometric bounds. The placement check uses the path length only when the object, the brushed stroke, and every enclosing group or layer have no visible effects. In that case, the brush also contributes no paint when the first copy falls past the end of the path. For Random size or spacing, the placement check uses the smallest value in the corresponding range. In preview mode, geometry-changing and projected 3D effects fall back to the preview bounds center. When Align to Glyph Bounds is enabled for the selected point or area text, the fallback uses its original glyph ink bounds if the text has ink, including the character stroke outset in preview mode. Align to Selection weights the centers by outline or bounds area when any outline is usable. If every object falls back, Align to Selection uses the center of the collective bounds. Align to Artboard and Align to Key Object use the center of their target. An object in a blend key that the blend turns or moves is measured and moved where the canvas draws it",
            has_selection_or_guides,
            align
        ),
        cmd!(
            "object.distribute",
            "Distribute",
            ["Window", "Align"],
            None,
            "{horizontal?: \"left\"|\"center\"|\"right\", vertical?: \"top\"|\"center\"|\"bottom\", spacing?: pt (used with a key, select.key: the key object, or the key guide, select.key {guide}, stays put and the lines are placed this far apart, outward from its line, in their order on that line; 0 puts them all on its line; a key guide along the axis leaves everything where it is; not used without a key, or with anchor points selected and no key object or key anchor), to?: \"selection\"|\"artboard\"|\"key\" (default: the key while there is one, else the selection; \"key\" without spacing distributes as \"selection\" does, except that with anchor points selected a key object's own points stay put; with anchor points selected, with \"selection\" or \"artboard\" the key anchor is not the key and all the points are spaced as without one; not used with spacing and a key object; with a key guide, \"selection\" or \"artboard\" distributes without it as the key), artboard?: index (0-based; with to: \"artboard\", the artboard to distribute across; the app passes the active one; default: as object.align's), bounds?: \"preview\"|\"geometric\" (default: the Use Preview Bounds preference; preview bounds take in strokes, geometry effects, projected 3D art and the reach of shadows, glows and blurs; type measured by Align to Glyph Bounds keeps its glyph ink), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles)} space the selected objects' left edges, centers or right edges (top edges, centers or bottom edges) in their order on that line, with the selected ruler guides across the axis (vertical ones for horizontal; #1597): a guide has no size, so its edges and center are its line, and guides along the axis stay. Without spacing and a key they are spaced evenly, the first and last stay put, and fewer than three don't move; with spacing and a key, see spacing (two are enough); with to: \"artboard\", the first one's left (top) edge goes to the artboard's left (top) edge, the last one's right (bottom) edge goes to the artboard's right (bottom) edge, and two are enough. With anchor points selected (Direct Selection), the points are spaced evenly between the first and the last along the axis instead (#1636); with spacing and a key object or a key anchor (select.key {id, anchor}), the key stays put and the other points are placed spacing apart, outward from its line, in their order along the axis; with a key object, no spacing and to omitted or set to key, its own points stay put and the others are spaced among themselves. Negative spacing reverses the steps and can move points across the reference line or bounds. Pixel snapping can move a key anchor on a newly horizontal or vertical segment. Align by Optical Center (prefs alignOpticalCenters) uses painted outlines and glyphs for center distribution, with bounds centers as fallback. Text with an inline graphic, an image glyph or a color glyph uses the fallback. A closed stroke-only shape with a brush uses its enclosed area when the stroke draws and falls back to its bounds center when the stroke leaves no paint. Calligraphic and bristle brushes and unresolved brush names use the stroke paint, and art, scatter, and pattern brushes use their artwork's paint. A scatter brush contributes no paint when its artwork has no geometric bounds. The placement check uses the path length only when the object, the brushed stroke, and every enclosing group or layer have no visible effects. In that case, the brush also contributes no paint when the first copy falls past the end of the path. For Random size or spacing, the placement check uses the smallest value in the corresponding range. In preview mode, geometry-changing and projected 3D effects fall back to the preview bounds center. When Align to Glyph Bounds is enabled for the selected point or area text, the fallback uses its original glyph ink bounds if the text has ink, including the character stroke outset in preview mode. An object in a blend key that the blend turns or moves is measured and moved where the canvas draws it",
            can_distribute,
            distribute
        ),
        cmd!(
            "object.distributeSpacing",
            "Distribute Spacing",
            ["Window", "Align"],
            None,
            "{axis?: \"horizontal\"|\"vertical\" (default: \"horizontal\"), spacing?: pt (the key object, select.key, or the key guide, select.key {guide}, stays put and the others are spaced from it; a key guide along the axis leaves everything where it is), to?: \"selection\"|\"artboard\"|\"key\" (used without spacing, and with a key guide; with anchor points selected, with \"selection\" or \"artboard\" the key anchor is not the key and all the points are spaced as without one; default: the key while there is one, else the selection; \"key\" without spacing spaces as \"selection\" does, except that with anchor points selected a key object's own points stay put), artboard?: index (0-based; with to: \"artboard\", the artboard to space across; the app passes the active one; default: as object.align's), bounds?: \"preview\"|\"geometric\" (default: the Use Preview Bounds preference; preview bounds take in strokes, geometry effects, projected 3D art and the reach of shadows, glows and blurs; type measured by Align to Glyph Bounds keeps its glyph ink), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles)} without spacing, make the gaps between the selected objects equal, in the order of their left (top) edges, with the selected ruler guides across the axis as items with no size (#1597; guides along the axis stay): the first item's left (top) edge and the last one's right (bottom) edge stay put, or with to: \"artboard\" go to the artboard's left (top) and right (bottom) edges. With anchor points selected (Direct Selection), the points are spaced evenly along the axis instead, or `spacing` apart from the first (#1636), or with a key object or a key anchor (select.key {id, anchor}) `spacing` apart outward from the key anchor or the full bounds of the key object, which stays put; with a key object, no spacing and to omitted or set to key, its own points stay put and the others are spaced among themselves. Negative spacing reverses the steps and can move points across the reference line or bounds. Pixel snapping can move a key anchor on a newly horizontal or vertical segment. An object in a blend key that the blend turns or moves is measured and moved where the canvas draws it",
            can_distribute,
            distribute_spacing
        ),
        cmd!(
            "object.pushTogether",
            "Push Together",
            ["Window", "Align"],
            None,
            "{axis?: \"horizontal\"|\"vertical\" (default: \"horizontal\"), spacing?: pt (added where the outlines touch; with a negative value no two objects overlap by more than that; default: 0), bounds?: \"preview\"|\"geometric\" (default: the Use Preview Bounds preference; \"preview\" takes in strokes and geometry effects, and not shadows, glows or blurs), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the art; default: prefs transformPatternTiles)} slide the selected objects along the axis until their outlines touch, then leave `spacing` between them measured along the axis, so that slanted or curved sides meet and the bounding boxes can overlap. Objects in each other's way keep the order of their left (top) edges: one that leans over another stops just after the other's edge, even when they do not touch yet. The key object (select.key) stays put and the others come to it from both sides; without one, or when it has no outline, the first object with an outline stays put. Each object stops at the first outline in its way, and one that has none in its way stays where it is. An object without an outline, such as a clip group whose clipping region is empty, stays put and stops nothing. A path without paint still counts. Type counts by its glyphs, a clip group by its clipping path, images and placed files by their frame, and gradient meshes, art in perspective and type with inline graphics by their box. 3D art and brushed strokes count by their box with preview bounds, and by their path with geometric bounds. A selected object whose outline takes too much work to follow counts by its box, and so does each part of an object that is nested too deep; the reply then includes a warning, even when nothing moves. When the whole selection takes too much work, the command is an error and nothing moves. An object aligned to the pixel grid snaps to it after the move, as with object.align, so it can end up to half a point from the meeting point. An error with anchor points selected, or when fewer than two of the objects have an outline; selected ruler guides stay put",
            can_push_together,
            push_together
        ),
        cmd!(
            "object.setBounds",
            "Set Bounds",
            [],
            None,
            "{x?, y?, width?, height?, drawn?: bool (false; true: the bounds are those of the objects where the canvas shows them, as in object.transform), reference?: whole number 0..8 (9-point grid; default: 4, center; a live call rejects values above 8; a saved step uses 8), proportional?, basis?: \"box\"|\"page\" (default: \"box\"; \"page\": width, height and the reference point are those of the bounds square to the page, as the Transform panel's fields set them, and a size scales along the page's axes, which slants art turned by an angle that is not a multiple of 90 unless the scale is proportional), origin?: [x, y] (a page point to keep in place before pixel snapping; omitted or null: use the reference point; an error with x or y, or with anchor points selected that move on their own), strokes?, symbolArtStrokes?: bool (as object.scale), repeaterExtent?, repeaterExtentDefault?: bool (as object.transform's), corners?, copy?: bool, patterns?: bool (Transform Patterns), clampPreview?: bool (default true when previewing whole-object sizing: apply a minimum scale of 1e-4 on resizable axes; page basis also clamps the magnitude of mirrored scales and can refit the unclamped side of an unlinked preview; box basis clamps nonnegative scales; false disables the minimum scale; with Use Preview Bounds, a negative size adds twice any fixed margin that increases the measured size to the requested magnitude), typeAreas?: bool (area type: the frame is reshaped and the text reflows at its size; an explicit origin that moves the reshaped frame past its coordinate limit rejects the edit), objects?: bool (Transform Objects, as object.move), interpolate?: bool (with anchor points selected and only x or y changed: as path.moveAnchors's; default: prefs interpolateControlPoints), guideBox?: bool (as object.rotate's), guideLines?: bool (as object.rotate's), keyObjectEach?: bool (as object.transform's: the values are those of the key object, and each other selected object scales as much about its own center; default false)} (Transform panel; values that the selection has already change nothing and, without copy, record no undo step; a width or height of 0 leaves that side of the art, measured without its preview margins, 0.001 pt long, or with proportional the longer side, which ends longer on very thin art, so a later size brings the art back; a side already that short keeps its length, with proportional only when the longer side is that short; a new width or height for a side with no length to scale, such as a horizontal line's height, leaves that side as it is and returns a warning, which a whole-object preview has only with clampPreview false; with basis \"box\", whole-object width/height and the reference point follow the bounding box, rotated with rotated objects; hidden group members transform with the group; visible members set its box when any are present; x, y are page coordinates; with Use Preview Bounds the values measure the visual bounds; with the typeGlyphBounds preference, each point type object selected as an object (not inside a selected group) is measured by its glyphs' ink (underline and strikethrough included), which the scale gives the size asked for; strokes/corners as object.scale; when the pixel-grid snap would leave a width or height given more than half a point off its fitted target, a pixel-aligned selection is sized again for the nearest whole-point size (Page sizing accounts for fixed preview margins when rounding the geometric size and keeps the reflection), kept only when its snapped size is nearer after Global Edit propagation, linked dimension rebuilds, path placement, and connector routing, with copies measured at their own path stops and with their bindings released; whole-object Box sizing compares the placed box axes, and Page sizing compares the page axes; sizing requires exact bounds within the work limit for transformed art, preview effects and brush art; position edits can use estimated bounds; page-based edits and edits with an explicit origin report a warning when pixel alignment takes precedence; with anchor points selected (Direct Selection) during an object edit without copy, the values are the combined bounds of those points and whole objects, square to the page regardless of basis, and only that selected art moves or scales, as with object.move (#1824))",
            has_selection,
            set_bounds
        ),
        cmd!(
            "object.setLength",
            "Set Length",
            [],
            None,
            "{ids?: [id…] (selected first; default: the selection), length: pt (0.01 or more: the length the selected paths have together afterwards), origin?: [x,y] (the page point the selection scales about; default: the center of the bounding box including selected ruler guides that scale with the objects), drawn?: bool (false; true: as in object.scale), copy?: bool (default false: makes copies and adds an undo step even if the length already matches), strokes?: bool (Scale Strokes & Effects, as object.scale), symbolArtStrokes?: bool (as object.scale), corners?: bool (Scale Corners: live corner radii scale; default: the preference; false: absolute radii stay and relative radii scale with the shape), patterns?: bool (Transform Patterns, as object.scale), guideBox?: bool (as object.scale), guideLines?: bool (as object.scale)} scale the selection evenly so its total outline length is within one millionth of `length` or 0.00001 pt, whichever is greater → {ids, length}. The reply gives the measured outline length, a compound path's pieces and the paths of groups, blends, envelopes and repeats included, hidden and locked ones too; guides, type, images and symbols add nothing, and strokes and effects do not count. A path selected inside a compound path or a group is measured and scaled on its own; a selected layer adds no length and stays in place. An error that changes nothing: a selection without a path to measure, a path of which only some anchor points or segments are selected with Direct Selection, and a length for which no scale is found that reaches it within tolerance, as with edges aligned to the pixel grid or a connector joined to an object that is not selected. Without copy, paths that already have the length stay as they are, without an undo step.",
            has_object_selection,
            set_length
        ),
        cmd!("object.expandShape", "Expand Shape", ["Object", "Shape"], None, "{} convert live shapes to plain paths", has_selection, expand_shape),
        cmd!(
            "object.setLiveShape",
            "Live Shape Properties",
            [],
            None,
            "{id?, ids?, radius?: pt, kind?: \"round\"|\"invertedRound\"|\"chamfer\", recoverRoundedCorners?: bool (make recognizable circular corners editable on expanded paths), relativeRadii?: bool (Relative rounding: store radii as fractions of each corner's maximum so they scale with the shape; it applies to a whole live rectangle, live polygon or path with Live Corners; a plain path, an ellipse and a line are left as they are, with no undo step), corners?: [i…], rectanglesOnly?: bool (only the live rectangles among the targets; the other objects stay as they are), items?: [{id, corners?: [i…]}] (several objects, each with its own corners, in place of ids and corners: the canvas's corner widgets across a selection), sides?: n (a new side count, or a resize that changes its drawn corner layout, drops the polygon's key anchor, selected anchors and segments), polygonAngle?: degrees (counter-clockwise from its first vertex straight up), polygonRadius?: pt (centre to vertex), sideLength?: pt (sets the radius), makeSidesEqual?: true (a polygon scaled unevenly: drops the uneven scale and shear, keeping its centre, angle and mean radius), points?: n (a live star's point count, a whole number from 2 to 1000; its corners keep the radius they shared; a new point count drops its selected anchors and segments; not with radius or kind), ratio?: above 0 and up to 1 (a live star's inner radius over its outer radius; the outer radius stays; a change to the corners a rounded star cuts drops its selected anchors and segments, and is an error with radius or kind), pieStart?, pieEnd?: degrees (an ellipse's pie, counter-clockwise from 3 o'clock; 0 to 360 is the whole ellipse. Pies with two or three anchors stay within the bounds of the original ellipse in its own frame; a change to effective partial pie angles, or between a partial pie and a whole ellipse, drops its key anchor, selected anchors and segments), invertPie?: true (swaps them: the other part of the ellipse), constrainPie?: bool (Constrain Pie Angle: with one of pieStart and pieEnd, not both and not with invertPie, the other angle moves by as much, so each ellipse keeps its span), lineLength?: pt (a live line's length, above 0; its first end stays), lineAngle?: degrees (a live line's angle, counter-clockwise from 3 o'clock, from its first end to its second; it turns about its midpoint), rectangleAngle?: degrees (a live rectangle's, counterclockwise from level), ellipseAngle?: degrees (a live ellipse's, counterclockwise from level; its pie turns with it), strokes?, symbolArtStrokes?, patterns?: bool (Scale Strokes & Effects, its scaling of symbol instances' art strokes and Transform Patterns, as object.scale takes them; default: the preferences)} (a new angle, polygon radius or side length, makeSidesEqual, lineLength or lineAngle moves, scales or turns the object as a transform does, so a linked opacity mask, placed gradients and (with `patterns`) pattern tiles go with the shape, and with `strokes` its strokes and effects scale, while corner radii in the mask keep their size; a line takes the turn and even scale that take its old ends to its new ones; the bounding box keeps its angle, and a line's connector ports then stay on the art when object.rotateBoundingBox turns the box; rectangleAngle, ellipseAngle and polygonAngle turn each shape of that kind about its own center and leave other objects as they are; a pixel-aligned shape then goes back on the pixel grid, as after other edits, which can move its center or change its size; an angle that is not a number is an error, and `null` counts as an omitted key; a shape that a turn would take past the document's coordinate limit (±4,000,000 pt on a standard canvas, ±1,000,000,000 pt on an infinite canvas) is an error that changes nothing; Live Corners on any path: radius and kind set its corners (anchors that aren't smooth, where two sides, straight or curved (#1144), meet at an angle): `corners` (anchor indices of the path with its corners uncut, counting every subpath's anchors in order: a rectangle's 0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left; a polygon's from the first vertex clockwise), else the corners with a Direct-Selected anchor, else every corner; each radius is drawn no larger than half the corner's shorter side allows; a path that isn't a live shape keeps its uncut outline so its corners stay editable, and is plain again once no corner stores a radius or a corner kind other than round (a corner that an anchor move straightens draws no arc but keeps its radius and the path stays live); sides: a polygon's, which keep the radius they shared; the polygon params apply in that order: sides, makeSidesEqual, polygonAngle, then sideLength or else polygonRadius; a line's lineLength applies before its lineAngle)",
            has_selection,
            set_live_shape
        ),
        cmd!(
            "object.setPixelAligned",
            "Align to Pixel Grid",
            [],
            None,
            "{ids?|id?, on?: bool (default true)} → {ids (the objects whose property changed)} (Transform panel › Align to Pixel Grid: on, each object's horizontal and vertical straight segments move to whole points, or half points when a visible, painted centered stroke has an odd weight, its stroke weights of 1 point or more become whole points (a weight below 1 point is kept), and every later move, scale, rotation, reflection, Transform Each, Align move, Transform panel change, move of direct-selected anchors or of one anchor (path.moveAnchor), path.setAnchors, object.setLiveShape, move of a compound path's path on its own, artboard move or resize that carries the art (artboard.move, artboard.setProps) or copies it (artboard.move with copy, Duplicate Artboards), every copy that edit.duplicate or a paste moves and object.slice.move of an object slice snaps them again, as does every stroke.set, stroke.weightUp or stroke.weightDown edit (which also rounds a new weight of 1 point or more) and every appearance.setItem, appearance.addStroke, appearance.removeItem, appearance.clear, appearance.reduceToBasic, appearance.showAllHidden, appearance.transfer, appearance.copyFrom, paint.setStroke or graphicStyle.apply edit, and every other command that changes the object; diagonal segments and curves keep their shape apart from the anchors they share with those segments, and coordinates that differ stay at least 1 point apart; a live rectangle, polygon, line or pie moves and scales as a whole to the snapped bounds (a full ellipse, all curves, stays as it is), and a path with Live Corners snaps the outline its corners are cut from; a compound path snaps its paths with its own stroke, Make Compound Path from an aligned path or compound path gives an aligned compound path whose paths drop the property, and Release Compound Path gives each path the compound path's property; off, the object keeps its geometry and stops snapping. Only paths and compound paths can be aligned: type, images, groups, guides, paths inside a compound path and other objects are an error and nothing changes. One undo step; nothing changes and no undo step is made when every object already has the value. Saved in the native file)",
            has_selection,
            set_pixel_aligned
        ),
    ]
}
