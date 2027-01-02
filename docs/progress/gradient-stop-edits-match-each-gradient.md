# Gradient stops: each selected gradient keeps its own stops

With several gradients selected, an edit of a stop or a midpoint changes the matching stop of each gradient. The other stops, the colors and the placement of each gradient stay. This covers:

- a color from the Color panel, the Color Wheel, the Color Picker, a swatch or the stop eyedropper, and Invert and Complement, which start from the color that each gradient's own stop has
- Opacity, Location and Delete Stop in the Gradient panel, and the fields of the stop popover
- a stop added, copied, moved or dragged off on the Gradient panel's slider or the Gradient tool's bar, and two stops of the slider that exchange their colors

Before, adding, copying or deleting a stop gave every selected gradient the stops of the one shown. A color from the Color panel turned gradients that differ into that solid color. After a move past a neighbor in only some of the gradients, the next edit changed another stop in the others.

A stop added with a click gets the color that each gradient shows at that place. In a CMYK document, that is the mix of the inks of the stops beside it. In the art of an opacity mask, it is the mix of their colors on screen. A gradient with two stops keeps both when the others lose one. A stop or a diamond that is dragged away and back to its place, on the slider or on the Gradient tool's bar, changes none of the gradients. A stop at an end of the bar that is dragged past that end changes none of them, and neither does an arrow key toward that end. A stop that an edit moves past a neighbor in some of the gradients keeps its matching stops, for the session and through Undo and Redo. Each gradient keeps the matches of the last 256 sets of gradients that it was edited with. Stop edits in the panels and on the bar leave freeform gradients as they are. A color that `paint.sampleColor {stop}` samples into a stop of a freeform gradient changes the stop with that index in each selected gradient, and the point that it stands for. An edit of the selected freeform point changes that point in each selected gradient. Invert and Complement start from the color that the point has in each. Selected art without the point, such as a solid color, stays as it is. Undo takes back each edit in one step.

`paint.editGradient {stop}` has `action` (`edit`, `add`, `copy`, `remove` or `swapColors`), `recolor` (`invert` or `complement`), `matching` and `recolorFreeform`. Without `matching`, `index` still counts the stops of each gradient separately. With `recolorFreeform`, the edit changes freeform art too, and its points take the colors along the edited stops. The points cannot link to a swatch, so the edit of such art with a global or spot swatch is an error.

`countIn` names the gradient in which the indices of a `matching` edit count. A recorded step keeps it, so that a replay changes the same stops with any tool active.

`paint.freeform.setPoint` has `recolor` and `skipMissing`. With `skipMissing`, an edit leaves out targeted art without the point. It fails only when none of the art has the point.
