With Use Preview Bounds on, the bounding box, the Transform panel, Align, Distribute, Distribute Spacing and
`object.setBounds` take in raster effects on an object, on its fills and strokes, on the members of its groups that
do not clip, and on a clipping path's strokes. A Drop Shadow adds a copy of the art moved by its X and Y Offset and
grown by its Blur, Outer Glow and Gaussian Blur grow the art by their Blur and Radius, a pixel filter grows it by how
far it paints, and Effect › Rasterize adds its image. Create Clipping Mask clips the image and the earlier
effects baked into it, to the art's outline or, after an earlier Rasterize with a white background, to that image.
When the outline fills nothing, as a straight open path does, the image is empty and later
shadows, glows, blurs and pixel filters other than an SVG filter add no reach. A Rasterize with a white background
measures as the whole image: over the art with the same room on every side for the effects before it, also after a
Rasterize with Create Clipping Mask cut the paint. An object's own effects are measured around what it paints, without
its unpainted members, its fills and strokes at 0% opacity and the art outside its clipping path, and its editing box
is added to that. A later Transform effect that moves the image also moves its clipping outline. Each
Transform copy is measured with the effects it carries. A clipping group or layer clips the effects of its own
fills and strokes, and objects at 0% opacity retain their editing bounds. A fill or stroke at 0% opacity adds no reach
unless it has an SVG filter or a Rasterize with a white background. Inner Glow, Feather and shadows and
glows at 0% opacity add no reach. A symbol instance is measured with the raster effects in its symbol's art, also
when a group, a clipping group, another symbol or an effect of the instance holds or reshapes it. A blend,
envelope or repeat is measured with the raster effects on the steps, bent art and copies it draws, and area type and
type on a path with those on the type's frame or path, also when the type clips a group and in a symbol's art.
A raster effect on a fill or stroke of type in a blend, a repeat or a symbol's art adds reach where the type is drawn as
outlines: on type with a geometry effect, a 3D effect other than Revolve or a perspective, in a group with a geometry
effect, a 3D effect or a Pathfinder effect that cuts its members, in a Repeater with a distorted boundary, and when the blend or repeat, or a
symbol instance whose art holds it, has a perspective or an effect of its own other than Crop Marks and Vector Halftone.
A geometry or raster effect on the symbol instance's fill or stroke also outlines the type. An envelope always
draws its type as outlines. An Intertwine group is measured with its raster effects in an envelope, which draws them, and
outside one only when it has Vector Halftone, a color adjustment or a 3D effect, which draw the group with its other
effects. The copies of a Repeater that clips them add no reach past its boundary, or past the shape a distorted boundary
takes, and the Repeater's own effects still do. One object is measured in several passes when it holds Rasterize images on
white, SVG filters or Radial Blurs. In one pass, evaluating the blends, envelopes and repeats makes at most 131,072
objects, not counting those with a geometry or 3D effect or a perspective of their own, and the art of at most 4,096
symbol instances is measured. Instances that place the same art at the same scale, angle and shear can count as one. All
the passes together take at most 2,097,152 units of work: 1 for each pass, for each blend, envelope or repeat evaluated
and for each object that one makes, and 32 for each symbol instance whose art is measured. Past any of these limits the
others are measured without the raster effects in them, and `object.setBounds` with a width or height returns an error.
With only `x` or `y` it moves the object by the box measured without those effects.
Type measured by its glyphs with Measure Type by Glyph Bounds or Align to Glyph Bounds keeps the ink of its glyphs
without the reach of its raster effects. Shadows and glows are cast by the art and the ones before them. Blurs and filters
change the art separately. A 100 pt square with a Drop Shadow at X and Y
Offset 7 pt and Blur 5 pt measures 112 pt. [Create drop shadows](https://helpx.adobe.com/illustrator/using/drop-shadows-glows-feathering.html)
describes the Blur distance. Tests: `crates/engine/src/tests/previewbounds.rs`, `crates/engine/src/tests/typeglyphbounds.rs`
and, against the painted pixels, `crates/render/src/tests/previewbounds.rs`.
