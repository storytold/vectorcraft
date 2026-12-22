# Centerline variable width follows the outline

With `variableWidth` on, `addon.pathtools.centerline` measures the width profile of each open stroke from its path to the source outline, separately on the left and the right. The stroke follows the outside of bends, square corners and the ends of junctions, where a profile of inscribed circles fell short of the outline. The skeleton is smoothed before fitting. If that fit leaves the shape, a tighter fit uses the samples from before smoothing. The profile keeps only the points its curve needs to stay within half the tolerance of the measured distances.

A free end without a recovered square or round face runs on to the outline, and its profile closes there. This fills slanted, tapered and pointed ends and allows a square cap opposite an unclassified end.

With `variableWidth` on or off, the mask is filled one row at a time between the outline edges that cross the row, so its cost depends on the cells and the crossings instead of the anchors. Quadratic curves stored as cubic curves, which outlined type can contain, are sampled where they are drawn. A command is limited to 50,000,000 mask cells, 4,000,000 straight pieces of outline, and 200,000,000 crossings of outline edges with rows of cells. The limits for one object have not changed.
