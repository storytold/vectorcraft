# Transform after Rasterize on groups, layers and live objects

A Transform effect listed after a Rasterize effect of a group, a layer or a live object such as a blend, an envelope or a repeat turns and scales the image that Rasterize makes, with its pixel grid, as it does for a path, type, an image or a symbol instance. Copies each show that image, and raster effects listed after the Transform effect paint around the images in all their places. The image turns about the center of the box that its members have after their own geometry effects, without ruler guides. The canvas, the object's bounds, Use Preview Bounds, Object › Rasterize, Expand Appearance and exports use the same places. The limits on places, draws and nesting are those of other objects.

A symbol instance that becomes a group, as with Break Link to Symbol, keeps the image where it was, since the group follows the same order. A symbol instance whose fill or stroke has a Rasterize effect too now has its own Rasterize image turned and scaled in the same way.

Rasterize still makes its image of the moved art for a group, layer or live object in perspective, with a 3D effect, Crop Marks, Vector Bevel, Vector Halftone, a color adjustment or a live-effect plug-in that paints, for a template layer, for a Shaper group, and for one inside a group or layer whose own geometry effects reshape it.
