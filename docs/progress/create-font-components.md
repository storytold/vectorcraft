Create Font composes glyphs from mapped artboards and exports top and bottom accent anchor positioning in binary fonts.
Kerning suggestions resolve components used in the sample and skip nonspacing marks when the font positions them.
TrueType kerning suggestions collect sources of composed weight masters when custom metrics require outline measurement. CFF kerning suggestions allow unfinished weight rules.
If you assign a weight master to a spacing glyph, the master must have a nonzero advance.
Anchor coordinates stay fixed as the weight changes. Component recipes accept Unicode escapes for glyphs such as plus.
Composed glyphs and anchors follow the first component's custom left bearing and advance. Save Settings defers the horizontal weight-anchor check for a glyph composed from a component with a custom left bearing.
Save Settings rejects a spacing glyph recipe when its first component inherits a zero advance.
When the font positions marks, custom metrics for any combining mark must use an advance of 0.
