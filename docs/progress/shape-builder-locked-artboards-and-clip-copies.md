# The Shape Builder follows changed symbols, and copies of a clip group keep its region

While an artboard is locked, the Shape Builder reads the selected art again after any edit of the art or of a symbol, and after such an edit when the fonts, plug-ins or placed files changed. A symbol instance whose art grew onto the locked artboard locks the group around it, so that group gives no shapes any more.

When a new shape comes between the members of a clip group in a Live Paint or Shaper group, both copies of the clip group clip to the same region under a plug-in effect of the clipping path, as the effect is given all the path's fills and strokes in each. The same goes for a plug-in or geometry effect of the clip group, or of a group around it, that takes the strokes. The fills and strokes that the copies paint keep the shape they had.
