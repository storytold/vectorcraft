# Color adjustments of groups with geometry and Pathfinder effects

A color adjustment of a group or layer recolors what the group's geometry and Pathfinder effects make of its members. Exports and Expand Appearance now do this in the same order as the canvas. The art of a symbol instance that Offset Path or a Pathfinder effect reshapes takes the adjustment, wherever the adjustment is in the list of effects. A group with Transform effects alone moves its recolored members, unless one of them is, or holds, a group or symbol instance with such an effect.

A Pathfinder effect combines the members by their own fills and strokes. The result does not take a color adjustment that a member has on the object itself, on the canvas, in exports and in Expand Appearance.

A group with a 3D effect, Vector Bevel or Vector Halftone of its own still builds that art from the recolored members in exports and in Expand Appearance.

A symbol instance is reshaped by the effects of a group around it when its symbol shows itself only in the art of a disabled opacity mask that is not linked.
