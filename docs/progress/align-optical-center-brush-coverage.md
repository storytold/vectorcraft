Optical center alignment and distribution measure painted outlines. For closed stroke-only shapes,
calligraphic and bristle brushes use the base stroke paint, while art, scatter, and pattern brushes
use their artwork's paint. A missing brush name leaves the plain stroke in use. A pattern whose tile
draws nothing contributes no paint. Pattern brush corner tiles count only on paths where the brush
places them. Pattern brush start and end tiles apply only to open paths. An art brush whose artwork
has no width along the brush direction, and a pattern brush whose side tile has no width or an empty tile frame, draw
nothing, so the shape uses the center of its alignment bounds.

Brush pieces can draw when their root is hidden. Descendant visibility and object opacity still
apply. A painted type path, inline graphic, or color glyph can supply coverage when a brush stamps
text with unpainted characters. Crop Marks, white Rasterize backgrounds, inverted halftone dots,
and painted live effects can supply coverage on otherwise unpainted artwork. Freeform gradients
with automatic points and no stops paint opaque black. Each Align or Distribute command checks
each resolved brush's artwork once and evaluates the base paint of each calligraphic or bristle
stroke.

Text with an inline graphic, image glyph, or color glyph in a painted run uses the center of its
alignment bounds.

Align to Selection uses the center of the collective bounds when every object falls back to its
alignment bounds. Align to Artboard uses the artboard center, and Align to Key Object uses the key
object's optical center or its bounds center when it falls back.
