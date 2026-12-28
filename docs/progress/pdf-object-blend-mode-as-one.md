# PDF: an object's blend mode applies to the object as one

PDF export draws an object that has a blend mode at 100% opacity and paints more than once as one transparency group, as it did for groups and layers. Before, each fill and stroke of the object took the blend mode, so the inner half of a Multiply stroke also multiplied with the fill below it (#14635).

- It applies to several fills and strokes, type with a stroke, several styles, an underline, ruby or color glyphs, lines of type that overlap, brush strokes, gradients along or across a stroke, diamond gradients, patterns drawn tile by tile, gradient meshes, distorted images, images with spot plates from a PSD file, and symbol instances and placed documents whose art paints more than once.
- Color bitmap glyphs (emoji) of one type object that overlap take the mode of the type once.
- A line and an arrowhead that the file holds apart from it take the blend mode of their stroke or object once.
- It also applies to a fill, a stroke or an object in a symbol with a blend mode of its own, including Darken for simulated overprints. That mode took the place of the object's mode before.
- An object that paints once and whose paint takes the object's blend mode gets no group for that mode. Neither does an object whose only paint is drawn in pieces in a group of the paint's own opacity, or one without Isolate Blending that is drawn through an opacity mask the file holds apart from it: that group takes the mode.
- The group does not isolate when something in the object blends with or overprints the art below it, as on the canvas. Isolate Blending on the object keeps that art out.
- An object that holds more than 65,536 objects, or objects more than 32 deep, is drawn as a group without a look at what it paints.
- The mode of one fill or stroke still applies to each piece of its brush art, its gradient slices or its tiles.

PDF 1.3, EPS and SVG export already matched the canvas. Tests: `crates/pdf/src/tests/object_blend.rs` and `export::parts::tests` (vectorcraft-pdf).
