# Dimensions

The **Dimension Tool** is in the Modify section of the toolbar. Its strip offers **Linear**,
**Angular**, **Radial** and **Tool Options…** (double-clicking the tool opens Tool Options too).
The floating strip's placement area excludes the scroll bar strips in modes that show them.
Switching between Linear, Angular and Radial keeps the strip's width stable. On narrow canvases the
hint wraps and Tool Options moves onto a separate row when necessary (#12002, #12107).

- **Linear:** hover a path segment and drag outwards: releasing places the dimension. Or click two
  points (anchors snap, Shift constrains to 45°), then click to place. A click within 8 pixels of
  an anchor of any path, in groups and compound paths too, takes that anchor, and the dimension
  stays linked to it. A point on a segment stays at its place along the segment, also when the
  segment's anchors or handles are edited. Any other point is linked to the path under it, or,
  with no path under it, to the path at the other end, and moves, scales, turns and reflects with
  that path. Beside a path whose anchors and handles all lie on one line, such as a straight line,
  the point keeps its distance along and across the path: a reflection moves it as a half turn
  does, and a scale that is not uniform changes its distance across the path in proportion to the
  path's length. A press on an anchor picks it when the pointer moves less than 8 pixels
  before the release; a longer drag drags out the dimension of the segment under the pointer.
  The hover label shows the length along the segment. A placed linear dimension measures the
  distance between its ends along the chosen orientation. With Smart Guides on, both points also
  snap into line with other objects' anchors and centres. With Snap to Perpendicular or Snap to
  Tangent on, the second point also snaps onto a segment where the line from the first meets it square or grazes a curve. When the
  first point was picked on an anchor, the second also snaps onto the construction guides through
  it; any other first point has no construction guides through it. The guides
  show while hovering, before each click. VectorCraft's own rules decide where a point lands: an
  anchor within 8 pixels takes it first (with Use Preview Bounds on, except where a corner of a
  path's preview bounds takes it, as below); with Smart Guides or Snap to Point on, the end of a line
  of a visible, unlocked dimension already drawn (its dimension line, or the far end of an
  extension line) within 8 pixels takes it next, without a link to that dimension; a point on a
  guide stays on the guide where the pointer
  is, except that it moves onto a segment within the Smart Guides snapping tolerance, or, on a
  construction guide or a Snap to Glyph guide that runs at an angle, onto the place where that
  guide crosses another object's alignment line within twice that tolerance; a point that no
  anchor, guide, grid or pixel snapping places lands on the closest point of a segment, or of a
  line of a dimension already drawn, within 8 pixels. With Smart Guides and Anchor/Path Labels
  on, a point on an anchor or a line end shows the "anchor" label, and a point on a segment or
  line shows the "path" label. These rules apply to the Linear points. A first point picked on
  an anchor, on a segment or on a corner of preview bounds moves with that art when the art moves
  before the second click: the rubber band, Shift and the dimension start from where the art puts
  the point then. When that art is deleted before the second click, the point goes back to where
  it was picked.
  With Use Preview Bounds on (Preferences › General), a Linear point can land on the preview
  bounds of a path, a compound path, stroked type, or a group or layer with fills, strokes or
  effects of its own, wherever those bounds reach past the object's geometric bounds. The
  [linear dimensions help](https://helpx.adobe.com/illustrator/desktop/measure-and-align/plot-and-measure/plot-linear-dimensions-of-objects.html)
  describes measuring a stroked segment by snapping onto its preview bounds. VectorCraft's own
  rules decide where the point lands on them: a click within 8 pixels of a corner lands on it
  instead of on the anchor at the same corner of the object's geometric bounds, and any other
  anchor, of that object or of other art, that is nearer the pointer than the corner takes the
  point instead. A corner that is also an anchor, as on a path without a stroke, takes the anchor,
  and so does another path's anchor right on the corner. A click that no anchor, corner, line end,
  guide, grid or pixel snapping places lands on the nearest point of an edge of the preview bounds
  within 8 pixels when that edge is nearer the pointer than any segment or dimension line, and
  shows the "path" label. The corners and edges of paths made into guides and of the members of a
  compound path on their own are not snapped to. A point on a corner or an edge is linked to the
  path (in a compound path, group or layer, to the member path whose own bounds reach nearest to
  the corner, and for an edge to the member holding its nearer corner) and is held against its
  anchors. A point on the preview bounds of type, or held by type in a group, has no link and
  stays where it was picked. A point on a corner shows the "anchor" label. Neither kind of point
  starts construction guides for the second point. For an object that
  is not rotated, a horizontal or vertical dimension between two such corners measures, when it
  is drawn, the outside of the stroke, the width or height that W and H show in the Transform and
  Properties panels. The point then moves with the path's anchors, so a later change to the
  stroke weight, or a scale with Scale Strokes off, does not move it with the outside of the
  stroke.
  A linear dimension is aligned, horizontal or vertical, as the
  [linear dimensions help](https://helpx.adobe.com/illustrator/desktop/measure-and-align/plot-and-measure/plot-linear-dimensions-of-objects.html)
  describes: after the second click, clicking again places an aligned dimension, and moving the
  pointer away gives a horizontal or vertical one. Which one a pointer position gives is
  VectorCraft's own rule. When the pointer is beside the two points (the nearest point of the
  line through them lies between them) or on that line, the dimension is aligned. When the
  pointer is past either point, the line through the points and the perpendicular through that
  point divide the area beyond it into two quarters, one on each side of the line. The quarter
  that contains the direction straight up or down from the point gives the horizontal distance,
  and the quarter that contains the direction straight left or right gives the vertical distance.
  A click within 8 pixels of the second point, or of where the pointer was for the second click,
  places an aligned dimension. Two points on one horizontal or vertical line always give an
  aligned dimension. A dragged segment uses the same rule with its two ends.
  A horizontal or vertical dimension keeps its orientation when it or the art it measures turns,
  and shows the new horizontal or vertical distance, as the help describes for rotated objects. It
  shows 0 when its points lie on one line across its axis. When the line of a linked dimension
  lies outside its points, the line stays on the same side of the art, as far past the outermost
  point as before. An unlinked dimension that
  turns has its line where the turn puts it, or, when that would put it between the points, as
  far past the outermost point as before.
  With Smart Guides on, a linear dimension placed with its line within the Smart Guides snapping
  tolerance of the level of a parallel line of a linear dimension already drawn has its line on
  that level. The other dimension, and every layer and group it is in, must be visible and
  unlocked. The tool reads at most 20,000 visible, unlocked layers, groups and objects, from the
  frontmost back, so in a larger document a dimension past them is not a level. A line that
  moves off its level by more than 0.000001 pt across the span of both lines is not parallel. A
  level that would put the line more than 1,000,000 pt from its points is passed over, and the
  line goes where the pointer is. This is VectorCraft's own rule. With Smart Guides and
  Alignment Guides on, a guide runs along the level across both lines while the dimension is
  placed.
  The
  [linear dimensions help](https://helpx.adobe.com/illustrator/desktop/measure-and-align/plot-and-measure/plot-linear-dimensions-of-objects.html)
  describes plotting an object's horizontal and vertical dimensions by holding Alt
  (Option on macOS) over its path. With Alt held, hovering a path shows the box the path's strokes
  paint (described below), as a Smart Guide when Smart Guides are on and in the tool's own color when
  they are off, with its width and height beside the pointer when Measurement Labels are on.
  Clicking the path, then moving and clicking, places a dimension of the whole path; dragging out
  from the path places it on release. The rest is VectorCraft's own rule. With
  the pointer above or below the box the dimension measures the path's width, between its
  leftmost and rightmost points; to the left or right of the box it measures the height, between
  the topmost and bottommost points; past a corner, the side the pointer is farther out on
  decides. The points are read from the segments the path draws, curves included, and an anchor
  that starts no segment is left out. They are read again whenever the path changes, so a turned
  path shows its new overall width or height rather than that of its bounding box before the
  turn. The line keeps its distance from the whole path when the path changes or the dimension
  changes orientation. With Use Preview Bounds on or off, the box and the dimension reach the
  outside of the path's strokes, the width or height that W and H show with Use Preview Bounds
  on: each outermost point moves out to the edge of the box the strokes paint (a member of a
  compound path takes the compound path's strokes, with an arrowhead only where the compound path
  draws one on that member), and a dimension placed that way measures to there again when the
  path or its strokes change. Geometry effects are not included. A dimension of a whole path saved
  without `"preview":true` keeps measuring between the outermost points. Alt has this effect only
  before the first point is clicked.
- **Angular:** hover a corner where two straight segments meet and drag outwards. Or click two
  straight lines that meet (or would, extended), then click to place.
- **Radial:** hover a circle, or a segment that is a perfect arc, and drag: outwards gives its
  radius, inwards its diameter. Clicking it gives its radius. Ellipses have no single radius.
- **Moving a dimension:** the
  [linear dimensions help](https://helpx.adobe.com/illustrator/desktop/measure-and-align/plot-and-measure/plot-linear-dimensions-of-objects.html)
  describes repositioning a dimension by dragging it with the Dimension tool. With no points or
  lines picked, a press within 8 pixels of what a dimension draws (its lines, arrowheads and
  label), where it is the topmost object that can be edited, followed by a drag of more than 3
  pixels (8 pixels when the Linear tool finds an anchor, a corner of preview bounds or the end of a
  dimension line within reach of the press) moves that dimension, as one undo step. A segment of the art
  as near the press as the dimension's lines and label, or nearer, takes the press instead. The
  line of a linear dimension moves as far across as the pointer moves; the arc of an angular one
  moves as far as the pointer moves away from or toward the vertex, to no less than 12 points from
  it; a radius or diameter line turns about the center as far as the pointer turns, or toward the
  pointer when it was grabbed at the center. The dimension keeps what it measures and its link to
  the art. Isolation mode applies as it does to a click: with a part of a dimension isolated, the
  dimension is not dragged. A dimension that a geometry effect on it, on one of its parts or on a
  group around it moves or distorts is not dragged, except in Outline view and on a layer whose
  Preview is off, where effects are not drawn. With Smart Guides on, a linear dimension's line
  lands on the level of a parallel dimension line, as when it is placed; when two such lines lie
  on one level, the one nearer the pointer along it wins. A click there without a drag still picks a point.
  How far the dimension moves is VectorCraft's own rule.
- **Escape** or switching tools cancels a dimension being placed or moved.

**Tool Options** set the style of new dimensions: units (inches, millimetres, points, picas,
pixels, centimetres, metres, feet, yards), precision (0–6 decimals), scale, the dimension and
extension lines (weight, type, colour, arrows), and the text (font, size, colour, position and
alignment). **Position** is **Away from the Line** (the label on the far side of the dimension line
from the object) or **Between Line and Object**; **Alignment** is **Left**, **Center** or
**Right** along the line. **Save** keeps them for new dimensions; existing ones don't change. Confirming a control applies its
choice. Escape dismisses the control and retains its opening value (#9742).

**Arrow Style** lists **Filled**, **Open**, **Tick** and **None**, then every other built-in
arrowhead of the Stroke panel, each with a drawn preview before its name. Custom arrowheads are not
listed. A version that has the arrowhead in the Stroke panel but not in Arrow Style keeps the saved
arrows of such a dimension until it draws the dimension again, and then draws **Filled** arrows. A
version without the arrowhead does not open the file.

Scale means **drawing : real size**, independent of zoom. At **1:10** a 1 in line on the page is
labelled 10 in; at **10:1**, 0.1 in. It scales lengths, not angles or the size of text and arrows.

**Properties** shows a selected dimension's units, precision, line, arrows, text size, colour,
position and alignment; changing one changes that dimension. Extension-line weight and color have independent controls (#8292).
**Apply to All** gives every
dimension in the document its style; **Set as Default** makes it the style of new dimensions.

In a CMYK document, a dimension's line, extension-line and label colors retain their stored ink
values when the option colors stay the same, even if the document's color settings change. Changing
an option color converts it through the active settings, except that a new exact black uses 100% K
only. Explicit profile conversions convert the saved inks along with the art. Existing dimensions
saved without ink values acquire them when redrawn (#13204).

Measurements follow the art they measure through moves, scaling and anchor and handle edits,
undo and redo included. When the art is reflected, the line of a linked linear dimension goes to
the reflected side, as far past the outermost point as before. This does not happen for art whose
anchors and handles all lie on one line, such as a straight line, which a half turn puts in the
same place as a reflection, nor for a dimension of a whole path whose box through the path's
outermost points stays where it was, as after Reverse Path Direction or a reflection across the
middle of that box. An unlinked aligned dimension that is reflected, or scaled by a
negative factor, has its line on the reflected side of its points. Deleting the art, changing its number of anchors or whether it is
closed, turning an angle's arm into a curve, or making a measured circle or arc no longer circular
leaves its dimensions where they were, no longer linked, in the same undo step, rather than
attaching them to a different edge. Undo links them again. A linked dimension moved on its own
stays where it was dropped (its distance from the art changes); moved together with its art, it
keeps its distance.

Native `.vectorcraft` files keep the recipes and links. SVG, PDF and bitmap output contain
ordinary paths and text, so exported dimensions look the same. Ungrouping a dimension leaves its
paths and text as ordinary art. Object › Expand, Object › Expand Appearance, Type › Create Outlines
and Object › Path › Outline Stroke turn a dimension whose art they change into a plain group of that
art, also when they reach only a part of it: moving or scaling the group does not redraw it, it does
not follow the art it measured, and undoing the command gives the live dimension back. The menus dim
Object › Expand… while a whole dimension is selected without the art it measures, because its label
has appearance items; Object › Expand Appearance and the `object.expand` command still reach it.

When a whole dimension is selected together with art it measures, directly or in selected groups
without fills, strokes or effects of their own, Object › Expand, Object › Expand Appearance and
Object › Path › Outline Stroke leave the dimension's lines and label as they are and change only the
other art. The menus do not dim Object › Expand… for the label of such a dimension. If the new art no
longer fits the dimension's link, for example because its number of anchors changed, the dimension
stays where it was, no longer linked, as it does when its art is deleted. Undoing the command links
it again. When the art keeps its id and anchor count, the dimension stays linked and its label shows
the new length. When the dimension is all the command would change, the command changes nothing and
reports the error it gives for a selection with nothing to change: "Expand: nothing to expand",
"Expand Appearance: the selection has a basic appearance" or "Outline Stroke: no stroked paths
selected". A selected group with fills, strokes or effects of its own changes everything it holds
when its appearance expands, its dimensions included: a geometry effect is baked into their lines
and label, which become a plain group, and a blur, feather or inner glow turns them into part of the
image that replaces the group's art. Type › Create Outlines still outlines the label of a dimension
selected with its art, which turns the dimension into a plain group.

A dimension duplicated or pasted together with everything it measures measures the copies, and the
original goes on measuring the original art. The copy is first moved, turned or scaled as a dimension
without a link would be, then measures the copied art; an end that is not on the art stays where the
copy put it. The line of a copied dimension of a whole path stays as far outside the copied path as the
original's was, on the side the copy put it. One copied without all of that art, with only some segments
of a path it measures, or with art it can no longer measure (a circle scaled into an ellipse) keeps its
geometry and drops its link, so it never binds to unrelated art. One the copy leaves nothing to draw
(its ends meet) becomes a plain group beside the copied art.

## Commands

- `dimension.create`: two points, or a source (segment, angle, circle, arc, points, extent), the
  mode, the orientation of a linear dimension (`aligned`, the default, `horizontal` or
  `vertical`), offset and style; returns the group id and label. `{"kind":"extent","node":<id>}`
  measures a whole path, linear only: between its leftmost and rightmost points when horizontal
  or aligned, and its topmost and bottommost points when vertical. With `"preview":true` (what
  the tool records for an Alt-placed dimension; `false` when omitted, and any value other than
  `true` or `false` is an error) those points move out to the outside of the path's strokes. A
  version without the extent source does not open a file that holds one, and a version without
  `preview` measures such a dimension between the points themselves. `offset` is the distance of
  the dimension line from the first point: along the left normal of a → b for an aligned
  dimension, downward for a horizontal one and leftward for a vertical one. A negative offset goes
  the other way. An angular dimension sourced from a linked vertex anchor can use the vertex's
  resolved position without supplying a duplicate top-level coordinate (#9031).
- `dimension.update`: restyle or move existing dimensions, or change the orientation of linear
  ones. A new orientation keeps the line on the side of the points it was on. For a dimension of
  a whole path, a new orientation that would put the line more than 1,000,000 pt from its first
  point is an error unless the update also gives `offset`. `at: [x,y]`, applied after `offset`,
  puts a linear dimension's line through the point, gives an angular dimension's arc a radius of
  the point's distance from the vertex (at least 12 points), or turns a radius or diameter line
  toward it, keeping what the dimension measures. An update that changes nothing records no undo
  step.
- `dimension.applyToAll`: every dimension takes one dimension's style, in one undo step.
- `tool.select {"tool":"dimension"}` and
  `tool.setOption {"tool":"dimension","values":{"mode":"linear","style":{"units":"mm","scale":"1:10"}}}`
  (`mode`: `linear`, `angular` or `radial`). A `style` that omits `units`, `precision` and `scale` keeps the current
  measurements and does not change the document. If per-document measurements are enabled and the saved style cannot be
  read or fails validation, the document stores the measurements in use. A `style` with only one or two of these keys
  uses the defaults for the others.
- `tool.options {"tool":"dimension"}` opens the `dimensionOptions` dialog.

Recipes live on ordinary groups (the node's `dimension` field); rendering and export use their
generated children. Commands check options and bounds before changing anything. Linked
dimensions refresh inside `Session::edit`, sharing the source edit's undo step; documents without
any (`Document::dimensions` unset) skip that refresh.

## Pending changes (2026-12-22 UTC)

The command contract describes main. Contributor PR #10314 proposes inside, outside and automatic
arrowhead positions for short linear dimensions. PR #13100 proposes an opt-in setting for
per-document units, precision and scale. PR #13172 proposes CMYK-accurate display colors for
Dimension swatches. PR #13306 proposes clearing idle hover guidance when the pointer leaves the
canvas or moves under the interface. These remain open at this date.
