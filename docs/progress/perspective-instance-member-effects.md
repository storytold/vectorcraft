# Effects in symbol instances in perspective

When a symbol instance is on a perspective plane, the geometry and Pathfinder effects of the groups, compound shapes and objects in its symbol run on the flat art, before the plane. A group with Offset Path, for example, grows by the same distance on every side, and the plane then draws the larger shape. The same applies to an effect on a fill or stroke of a group. It also applies when the instance is part of a Pathfinder operation, when an envelope bends it, when a 3D effect builds from it, and when print outlines its overprinting type.

There are two exceptions, both for groups that hold an object whose fill or stroke has a geometry effect.

- Under a 3D effect, such a group runs its own effects after the plane.
- In print, when the active fill or stroke of the instance also has a geometry effect, such a group runs its own effects after the plane. An object that takes the effect of the instance counts as one with an effect.

A 3D effect on an object or group in the symbol builds its solid on the page, from the shapes that the plane draws. The effects of the objects inside that group, and of the groups around it, run before the plane. The effects in the same list as the 3D effect run on the page with it, in their order.
