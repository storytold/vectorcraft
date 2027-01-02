# Group effects on symbol instances, placed images and type

A geometry effect of a group or layer other than Transform, such as Offset Path or Roughen, reshapes what a symbol instance in it draws. This also applies to instances in the groups and symbols inside it. A Transform effect moves an instance whole, as before. An instance stays as it is in these cases:

- Its linked opacity mask holds a placed image, a symbol instance, a live object or type with an inline graphic.
- An object in its symbol has a linked opacity mask that holds one of these, or an image in its symbol has a linked opacity mask.
- Its symbol shows itself, in its own art or through other symbols.
- The group already holds the most symbol art that its effects can take.

The effect reshapes the art of the 3D effects in such a symbol too, unless the group has a fill or stroke of its own.

In a group or layer whose geometry effects are all Transform effects, a Transform effect listed after a Rasterize effect of a placed image, a symbol instance or any type turns and scales the image that Rasterize makes. The group's effects then move that image. For type this includes several runs, a stroke that the object adds to painted characters, the stroke of stretched characters, inline graphics and a painted frame. Under another geometry effect of the group, or with a raster effect such as Gaussian Blur listed after the object's Transform effect, Rasterize makes the image of these objects from their reshaped art. The current rule for a raster effect listed after the Transform effect is in [raster effects after a moved Rasterize image](raster-effects-after-a-moved-rasterize-image.md).

Exports place the image of type this way too when other type in the group stays type.
