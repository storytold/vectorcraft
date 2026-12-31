# Pathfinder closes thin gaps between shapes

Unite, Exclude and Merge, the live effects of the same names and compound shapes now join shapes whose edges run beside each other with a gap that is too thin to see. The commands and effects close a gap of at most the Precision, and at most 10 µm. Compound shapes close gaps of up to 0.01 pt. Gaps inside one path and shapes that touch only at a point stay as drawn. When the search reaches its work limit, the gaps stay and the Pathfinder commands and Expand Compound Shape give a warning.

The Pathfinder commands and Expand Compound Shape also warn when a geometry effect in a selected object could not be applied in full, for example because its plug-in is not installed. They take the object as the canvas shows it, with its other effects applied.
