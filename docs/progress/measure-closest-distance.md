# Measure Closest Distance

Object › Plug-ins › Path Precision Tools › Measure Closest Distance (`addon.pathtools.closestDistance`) measures the
shortest gap between the outlines of two selected paths or compound paths. It chooses the Measure & Inspect tool, which
shows the gap as a line between the two nearest points with its distance, angle and offsets, until the next press with
the tool. The status bar gives the distance and the angle too, for screen readers. The paths do not change and there is
no undo step.

Every subpath of a compound path counts, and a path of one anchor counts as its point. Strokes and effects are left out.
Outlines that cross or touch are 0 apart, and that measurement shows too. The two paths can have at most 10,000 segments
together.
