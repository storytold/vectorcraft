# Group effects on symbol instances, placed images and type

A geometry effect of a group or layer other than Transform, such as Offset Path or Roughen, reshapes what a symbol instance in it draws. This also applies to instances in the groups and symbols inside it. A Transform effect moves an instance whole, as before. An instance stays as it is when its linked opacity mask holds a placed image, a symbol instance or a live object, when its symbol holds an object with a 3D effect, and when the group already holds the most symbol art that its effects can take.

In a group or layer whose geometry effects are all Transform effects, a Transform effect listed after a Rasterize effect of a placed image, a symbol instance or any type turns and scales the image that Rasterize makes. The group's effects then move that image. For type this includes several runs, a stroke that the object adds to painted characters, the stroke of stretched characters, inline graphics and a painted frame. Under another geometry effect of the group, or with a raster effect such as Gaussian Blur listed after the object's Transform effect, Rasterize makes the image of these objects from their reshaped art.

Exports place the image of type this way too when other type in the group stays type.
