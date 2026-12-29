# Group effects other than Transform keep the pixel grid of member images

In a group or layer with a geometry effect other than Transform, such as Offset Path or Roughen, a Transform effect listed after a Rasterize effect of a placed image, a symbol instance or any type turns and scales the image that Rasterize makes. The group's effect reshapes the art in that image, and the image keeps its turned or scaled pixel grid. Each copy that the Transform effect makes has its own image. A raster effect listed after the Transform effect, such as Gaussian Blur, is applied to the placed images. This replaces what [Group effects on symbol instances, placed images and type](group-effects-move-member-images-and-instances.md) and [Group effects: raster effects after a placed image, and shapes of images](group-effects-raster-effects-around-images-and-image-shapes.md) say about a group with another geometry effect than Transform.

Rasterize makes the image from the reshaped art, in the pixel grid of the page, in these cases:

- The object has an opacity mask or a perspective of its own.
- An object in its art has a raster effect or an opacity mask of its own, or a fill or stroke with an effect.
- The Transform effect flattens the image, or its copies pass the 64-image limit.
- The group already holds the most art of images and symbols that its effects can take.

When Transform effects of the group scale strokes and effects, or move patterns, an SVG Filter effect listed after the Transform effect of type scales or moves with the type.
