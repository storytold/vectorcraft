# Color adjustments of groups with geometry and Pathfinder effects

A color adjustment of a group or layer recolors what the group's geometry and Pathfinder effects make of its members. Exports and Expand Appearance now do this in the same order as the canvas. The art of a symbol instance that Offset Path or a Pathfinder effect reshapes takes the adjustment, wherever the adjustment is in the list of effects.

A group with Transform effects alone moves its recolored members, unless it holds one of these at any depth:

- a group or layer with a Pathfinder effect or a geometry effect other than Transform;
- a symbol instance that becomes paths, because the instance, its active fill or its active stroke has a geometry effect. An instance whose Transform effect places its Rasterize image stays an instance and does not count, up to 64 images;
- a symbol instance in an envelope, in another live object with a geometry effect other than Transform, in a Repeater with Distorted on whose boundary has such an effect, or in an object with a 3D effect. An instance with a 3D effect of its own counts too.

The adjustment then recolors the art after the move. An instance beside them whose Transform effect places its Rasterize image keeps the colors of its symbol, on the canvas, in exports and in Expand Appearance. Type that only moves stays type in exports, also when it has a color adjustment of its own. A group whose copies each have Crop Marks and keep type as type is the exception: its members are recolored first, so the paths of its symbol instances keep the colors of the symbol. This exception does not apply when the Crop Marks go around all the copies.

A Pathfinder effect combines the members by their own fills and strokes. The result does not take a color adjustment that a member has on the object itself, on the canvas, in exports and in Expand Appearance.

A group with a Vector Halftone of its own builds its dots from the recolored members in exports and in Expand Appearance. The order for a 3D effect or Vector Bevel of its own is in [Color adjustments of shaded faces and inline art](color-adjustments-recolor-shaded-and-inline-art.md).

A symbol instance is reshaped by the effects of a group around it when its symbol shows itself only in the art of a disabled opacity mask that is not linked.
