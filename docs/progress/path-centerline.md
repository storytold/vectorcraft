# Centerline paths

Path Precision Tools can approximate center paths from closed filled paths and compound paths with
`addon.pathtools.centerline`. A half-tolerance binary mask supplies the medial skeleton; short terminal branches are
pruned before curve fitting. Source fills become strokes, with mean sampled width or a sampled variable-width
profile on open branches, with round caps and joins. Rings remain closed; variable-width rings are refused.
Source strokes and effects are ignored. The command refuses unsupported input and
work beyond its explicit budgets before changing artwork.

Object › Plug-ins › Path Precision Tools always lists Centerline…. The standard parameter dialog supplies themed,
keyboard-accessible fields and Preview, Cancel and OK through the existing dialog host. Each accepted edit is one undo
step. Saved and exported preferences that hold the removed `showCenterlineCommand` setting still load with their other
settings.

Each object is limited to 200,000 source anchors, 4,000,000 mask cells, 512 skeleton nodes, 1,024 skeleton branches
and 200,000 fitted anchors. The error for too many junctions and line ends, branches or fitted anchors names that limit
and says to raise the tolerance or to split the shape. Cell-anchor tests across the command are limited to 200,000,000. Clipping boundaries
and components too small to produce a center path are refused, as is an edit where pruning removes every branch of
one component. A contour without any interior sample is refused
rather than silently dropped; lower tolerance for a finer sample. This does not guarantee preservation of every
sub-tolerance feature in a self-intersecting contour. Cancellation is cooperative through sampling,
distance calculation, thinning, graph extraction and fitting. Errors preserve the whole selection. The result is
an approximation rather than exact reconstruction of arbitrary outlines.
