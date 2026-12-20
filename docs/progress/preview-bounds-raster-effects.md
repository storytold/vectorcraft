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
when a group, a clipping group, another symbol or an effect of the instance holds or reshapes it. Raster effects in
the source art of a repeat, blend or envelope, and on the fills and strokes of an area type's frame, are not measured,
also in a symbol's art.
Type measured by its glyphs with Measure Type by Glyph Bounds or Align to Glyph Bounds keeps the ink of its glyphs
without the reach of its raster effects. Shadows and glows are cast by the art and the ones before them. Blurs and filters
change the art separately. A 100 pt square with a Drop Shadow at X and Y
Offset 7 pt and Blur 5 pt measures 112 pt. [Create drop shadows](https://helpx.adobe.com/illustrator/using/drop-shadows-glows-feathering.html)
describes the Blur distance. Tests: `crates/engine/src/tests/previewbounds.rs`, `crates/engine/src/tests/typeglyphbounds.rs`
and, against the painted pixels, `crates/render/src/tests/previewbounds.rs`.
