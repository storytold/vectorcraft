# Effects in symbol instances in perspective

When a symbol instance is on a perspective plane, the geometry and Pathfinder effects of the groups, compound shapes and objects in its symbol run on the flat art, before the plane. A group with Offset Path, for example, grows by the same distance on every side, and the plane then draws the larger shape. The same applies to an effect on a fill or stroke of a group. It also applies when the instance is part of a Pathfinder operation, when an envelope bends it, when a 3D effect builds from it, and when print outlines its overprinting type.

In two cases, some objects run their effects after the plane:

- in a group with a 3D effect, which can be around the instance or in its symbol
- in print, when the active fill or stroke of the instance has a geometry effect

In these cases, the following objects run all their own effects after the plane:

- an object with a geometry effect on a fill or stroke, which in print can also come from the instance
- a group with a visible fill or stroke of its own, with or without an effect on it
- a group that holds one of these

A 3D effect on an object or group in the symbol builds its solid on the page, from the shapes that the plane draws. The effects of the objects inside that group, and of the groups around it, run before the plane. The effects in the same list as the 3D effect run on the page with it, in their order.
