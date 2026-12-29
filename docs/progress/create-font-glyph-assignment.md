# Create Font glyph assignment

Create Font assigns selected artboards to Unicode characters in document
order. It checks for duplicate mappings and renames the artboards in one
undo step. The drawing uses artboard names for glyph mapping.
The window says why Assign characters is dimmed.
With fixed spacing, the assignment checks advances when artboard names or mapped characters change.
Glyphs with custom metrics keep their saved advances.
A changed assignment can save fitted or fixed spacing with the glyph mapping in one undo step, after checking every mapped advance under the new mode.
The result lists unfinished glyphs whose fitted advances the assignment could not check.
The assignment rejects a mapping that would leave a saved ligature caret outside its glyph's advance.
