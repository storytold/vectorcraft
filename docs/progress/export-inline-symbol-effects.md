# Effects in the symbols that type shows inline, and in opacity masks, on export

When type shows a symbol inline and the symbol's art has a geometry effect, a Pathfinder effect, a 3D effect, Vector Bevel or a color adjustment, exports and Print now draw the art with that effect, as the canvas does. The effect applies at the size of the graphic. This includes type with a fill or stroke that is the clipping path of a clip group. The type stays type where the format allows it. The file has a further symbol for each size and angle at which type shows such a symbol. A graphic that does not fit in the 16,000,000 objects that one export writes for symbol instances keeps the symbol's art without these effects.

A group in a symbol can have effects of its own, such as Offset Path, around a Rasterize image that a Transform effect turns. An inline graphic of that symbol now shows the image of the reshaped art, as an instance does. An effect on the type, or on a group around it, also reshapes the art of its inline graphics before the images are made.

The same group can be in the opacity mask of an object in a symbol, blend, repeat or Intertwine group. Its effects now reshape the art before the image is made there too.

An inline graphic past the limits of 4,004 images, 4,004 places and 64,000,000 pixels shows the images made for the symbol, and the export gives a warning.
