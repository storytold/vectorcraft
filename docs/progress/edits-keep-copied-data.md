# Edits that copy or replace objects keep what belongs to them

- Object › Expand leaves an envelope in a group whose own stroke an effect reshapes. Threaded type in such an envelope keeps its place in its thread and its text, also type in perspective, which is outlined before Expand finds that the envelope stays. When Expand outlines the last frame of the thread, the text that frame has no room for goes on to the last frame that stays type.
- `leftLive` of `object.expand` lists the paths that have the strokes when a path keeps its strokes and its fills expand.
- `brush.placeArt` copies the art of each tile of a pattern brush apart from the group and the frame around it. Its connectors stay attached, also to an object with the ID 0.
- Search and Replace with a shape keeps the symbol set density of another object whose opacity mask holds objects with the same IDs, also after one of the two objects was moved.
- A radial, conic or diamond gradient keeps its aspect ratio and focal point in a library. Both are held to their ranges when a library file is read, and gradients that differ only in them are two items.
- When a raster effect of a group becomes an image, the hidden objects in it keep their place below or above the strokes and fills of the groups and clipping paths beside them.
- The two previews that a file keeps for a linked CMYK image are made in one set of color settings.
- `path.moveAnchors` checks every switch before the anchors move, and a reply with two warnings lists both in `warningDetails`.
- A saved Export for Screens step whose preset name is no text leaves settings that the next export can use.
