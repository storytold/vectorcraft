# PDF: an object's blend mode applies to the object as one

PDF export draws an object that has a blend mode at 100% opacity and paints more than once as one transparency group, as it did for groups and layers. Before, each fill and stroke of the object took the blend mode, so the inner half of a Multiply stroke also multiplied with the fill below it (#14635).

- It applies to several fills and strokes, type with a stroke, several styles, an underline or color glyphs, brush strokes, gradients along or across a stroke, diamond gradients, gradient meshes, distorted images, and symbol instances and placed documents whose art paints more than once.
- It also applies to a fill, a stroke or an object in a symbol with a blend mode of its own. That mode took the place of the object's mode before.
- An object that paints once is written as before, without a group. So is one drawn through an opacity mask, which is a group already.
- The group does not isolate when a fill or stroke of the object blends or overprints, or an object in a symbol, a placed document or a tile drawn on its own overprints: it still meets the art and the inks below, as before. A symbol or placed document that holds both an object that overprints and one that blends is an isolated group, as on the canvas. When such an object holds more than 65,536 objects, the group doesn't isolate.

PDF 1.3, EPS and SVG export already matched the canvas. Tests: `crates/pdf/src/tests/object_blend.rs`.
