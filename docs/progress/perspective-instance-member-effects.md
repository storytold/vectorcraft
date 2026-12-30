# Effects in symbol instances in perspective

When a symbol instance is on a perspective plane, the geometry and Pathfinder effects of the groups, compound shapes and objects in its symbol run on the flat art, before the plane. A group with Offset Path, for example, grows by the same distance on every side, and the plane then draws the larger shape. The same applies to an effect on a fill or stroke of a group. It also applies when the instance is part of a Pathfinder operation, when an envelope bends it, when a 3D effect builds from it, and when print outlines its overprinting type.

In print, as on the canvas, the effects of the instance's active fill and stroke are added to the art after the effects of its members have run. A symbol that shows itself is the exception: in print, its members take the instance's effects first.

A stroke with a weight of 0 pt draws nothing by itself, but a Rasterize effect with a white background on the instance's stroke makes it draw. The members keep such a stroke when their effects run, so it takes the instance's effects and draws in the shape that the members' effects give it. Strokes in opacity masks and clipping paths do not take the instance's effects, and neither do the strokes that a compound shape or a Pathfinder effect removes: those of every object with Trim, Merge, Crop, Hard Mix or Soft Mix, those that Outline replaces with its own, and those of the objects whose paint the result of a shape mode does not have. A Pathfinder effect that keeps strokes, such as Divide, also keeps a stroke of 0 pt on a group inside it, and one on an object in that group beside the group's own fill. The opacity of a group's fill or stroke fades its paint and not that white background.

A 3D effect on an object or group in the symbol builds its solid on the page, from the shapes that the plane draws. The effects of the objects inside that group, and of the groups around it, run before the plane. The effects in the same list as the 3D effect run on the page with it, in their order.

The plane draws the same shapes when the 3D effect is on a group around the instance:

- An object takes its own effects as one shape. The geometry effects on its fills and strokes do not change the solid.
- The fills and strokes of a group do not build a solid. The effects of the group change the objects in it.
- A compound shape with a fill or stroke of its own builds its solid from its combined area.
