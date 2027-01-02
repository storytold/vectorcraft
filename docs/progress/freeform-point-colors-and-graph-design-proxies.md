# Color Picker on freeform points, and the proxies beside graph design art

With several freeform gradients selected, the Color Picker recolors the selected point in each gradient that has it, as the Color panel does. The preview shows all of them, Cancel restores them, and OK records one undo step. Selected art without the point, such as a linear gradient or a solid color, stays as it is. When other objects are selected while the picker is open, or the point is deleted in one of the gradients, the picker changes nothing and asks to be opened again.

The paint commands leave out the art that a graph draws from a graph design. The Fill and Stroke proxies now leave it out too while another object is selected, so they show the paint that the next edit changes. The same objects count for:

- the "?" of mixed paints
- the fill, stroke and weight that new art takes from a selection
- Swap Fill and Stroke with the Shape Builder
- the color that `color.contrast` measures

A row of the design art that is active in the Appearance panel has no effect on the proxies while another object is selected. Design art that is selected alone still shows its own paint, except in the Gradient tool.

An object without paint, such as an empty group, also counts as another object. With only such objects beside the design art, or with only design art selected in the Gradient tool, the proxies show the paint for new art without the "?".
