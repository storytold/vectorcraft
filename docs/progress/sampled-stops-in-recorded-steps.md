# Sampled stop colors in recorded steps, and proxies beside an empty group

A recorded `paint.sampleColor` with a `stop` changes the same gradients on replay with any tool active. When the gradient that the proxy shows is one of several, and both freeform and other gradients are selected, the step keeps whether the color went to the freeform gradients too, as the new parameter `recolorFreeform`. Callers can also give it: true recolors the stop with the same index in each targeted gradient, and false leaves freeform art as it is.

A step saved without `countIn` and `recolorFreeform` samples into the first gradient that it changes. The stop index is checked against that gradient, so a stop that only the gradient of the active tool has is an error.

When an empty group is selected ahead of a painted object, the Fill and Stroke proxies show the paint for new art. `color.contrast` without `color` measures that paint too.

In the Color Picker, a color can make two runs of the selected text equal although the picked stop has another index in each. The picker then keeps working, and OK records one undo step.

In the Gradient panel, a stop that Insert adds and an arrow key moves in the same update gets the color and opacity that the gradient shows at the place where it was added.
