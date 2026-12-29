# PDF: effects in a symbol keep their size

PDF export makes the image of a shadow, glow, blur or other raster effect in a symbol's art at the size of each instance. Before, it made one image in the symbol's own small art and scaled it with the instance, so a 20 pt shadow offset became 60 pt in an instance three times the size of the art (#14634).

- It applies to scaled, turned, sheared and reflected instances, to symbols inside symbols, to art placed through 9-slice guides, and to instances in groups, clip groups, opacity masks and pattern tiles. Print uses the same images, and so does SVG for the effects it writes as images.
- Instances with the same scale, angle and look share their images. The file grows only with each different size. Art with a pattern, its own or one that an instance paints it with, or an opacity mask that doesn't move with its object, has images for each place.
- An instance's changes to a dynamic symbol now show in the images too. Its own color (the Symbol Stainer's) still doesn't.
- The images of the symbol's art at its own size are made only when something still draws them.
- An effect on an instance of a symbol with 9-slice guides goes around the art as the guides place it.
- A Warp, Convert to Shape, Transform or other effect that takes the box of its art has the box it has on the canvas, around a group that holds such instances and around an instance whose symbol shows others. The instances in it get art at their size after the effect.
- Type that shows a symbol inline keeps its layout, also when the symbol's art holds a turned instance.

A symbol keeps its own art while something draws it: an instance (in a layer, an opacity mask, a live object, a pattern, a brush, a graph design or another symbol), an inline graphic in type, or a graphic or Map Art map on a 3D object, on a type path or in a graphic style. Select All Unused in the Symbols panel looks in the same places.

Inline graphics in type, instances in live objects (repeats, blends, envelopes) and symbols in placed documents are written as before. So are instances past 1,048,576 objects or 4,000,000 anchors of art at their size, with a warning in PDF, SVG, EMF, WMF and PICT export and in print. A group in a symbol's own art that has an effect of that kind is written as before too, with the instances in it. Where one of these draws a symbol, the 9-slice guides of the symbols in it still apply at the size it is drawn at, and the effects in them keep the size of the symbol's art. PDF 1.3 and EPS already matched the canvas. Tests: `crates/engine/src/tests/pdfraster.rs` and `crates/engine-tests-paint/src/tests/brushsym.rs`.
