Optical center alignment and distribution measure painted outlines. For closed stroke-only shapes,
calligraphic and bristle brushes use the base stroke paint, while art, scatter, and pattern brushes
use their artwork's paint. A missing brush name leaves the plain stroke in use. Empty pattern
definitions contribute no paint, and pattern brush start and end tiles apply only to open paths.

Brush pieces can draw when their root is hidden. Descendant visibility and object opacity still
apply. A painted type path, inline graphic, or color glyph can supply coverage when a brush stamps
text with unpainted characters. Crop Marks, white Rasterize backgrounds, inverted halftone dots,
and painted live effects can supply coverage on otherwise unpainted artwork. Freeform gradients
with automatic points and no stops paint opaque black. Each Align or Distribute command checks
each resolved brush's artwork once and evaluates the base paint of each calligraphic or bristle
stroke.

Align to Selection uses the center of the collective bounds when every object falls back to its
alignment bounds. Align to Artboard uses the artboard center, and Align to Key Object uses the key
object's optical center or its bounds center when it falls back.
