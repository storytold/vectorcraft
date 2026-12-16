With Use Preview Bounds on, the bounding box, the Transform panel, Align, Distribute, Distribute Spacing and
`object.setBounds` take in raster effects on an object, on its fills and strokes, on the members of its groups that
do not clip, and on a clipping path's strokes. A Drop Shadow adds a copy of the art moved by its X and Y Offset and
grown by its Blur, Outer Glow and Gaussian Blur grow the art by their Blur and Radius, a pixel filter grows it by how
far it paints, and Effect › Rasterize adds its image. Create Clipping Mask clips the image and the earlier
effects baked into it. A later Transform effect that moves the image also moves its clipping outline. Each
Transform copy is measured with the effects it carries. A clipping group or layer clips the effects of its own
fills and strokes, and objects at 0% opacity retain their editing bounds. Inner Glow, Feather and shadows and
glows at 0% opacity add no reach. Shadows and glows are cast by the art and the ones before them. Blurs and filters
change the art separately. A 100 pt square with a Drop Shadow at X and Y
Offset 7 pt and Blur 5 pt measures 112 pt. [Create drop shadows](https://helpx.adobe.com/illustrator/using/drop-shadows-glows-feathering.html)
describes the Blur distance. Tests: `crates/engine/src/tests/previewbounds.rs`.
