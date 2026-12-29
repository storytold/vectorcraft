# Group effects: raster effects after a placed image, and shapes of images

In a group or layer whose geometry effects are all Transform effects, a placed image, a symbol instance or type can list a raster effect such as Gaussian Blur after the Transform effect that turns or scales its Rasterize image. The image then keeps its pixel grid, as it does without the raster effect, and the raster effect is applied to the placed image. Under another geometry effect of the group, Rasterize still makes the image of these objects from their reshaped art.

The own fills and strokes of a group or layer paint no shape for an image in it. This also applies to a distorted image in a blend, a repeat or another live object, and to a distorted image or an image under a Warp effect in a group with geometry effects. In a clipping path the outline of the image is still part of the region.
