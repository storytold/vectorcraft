# Fill and stroke on a selected blend

With a blend selected, the fill and stroke commands and the Stroke panel change
its key objects, and the steps follow. A stroke weight change no longer adds a
black stroke to the blend itself, so Release gives back the key objects with
their own colors (#12843). A blend that has a stroke of its own from the
Appearance panel still takes Stroke panel edits on that stroke, and the Layers
panel marks it. Edit Colors › Blend Front to Back, Horizontally and Vertically
grade a blend's key objects, and leave the hidden source paths of a Live Paint
group as they are. Clear Appearance and Reduce to Basic Appearance add
no empty fill or stroke to a blend.
