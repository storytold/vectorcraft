# Color adjustments of the art that solids are made from

The color adjustments of fills and strokes, and of the objects in a group, symbol, or live object, recolor the art before a 3D effect around it shades that art. The canvas, exports and Expand Appearance do this alike, also for the members that a clipping path cuts and for the meshes of a 3D model file.

A fill or stroke with a color adjustment no longer makes the object's own adjustment apply before the shading. The object's own adjustment still recolors the shaded faces once they are made.

A Rendered image takes the adjustments of the object it is made from, on the canvas and in exports, and those reach the symbol instances in a group.

Vector Bevel takes the adjustments of fills and strokes the same way. It shades the members of a group before their own adjustments recolor them.

The adjustment of type that is drawn as paths recolors its inline graphics in exports and Expand Appearance. Type is drawn as paths when it is in perspective, when a Pathfinder effect combines its letters, and when one of its fills or strokes has a geometry or raster effect.
