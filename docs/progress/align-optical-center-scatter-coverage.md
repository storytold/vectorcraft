Align by Optical Center treats a scatter brush stroke as drawing nothing when the brush's artwork has
no geometric bounds. If neither the object nor the brushed stroke has visible effects, the stroke also
counts as drawing nothing when the first copy falls past the end of the path. For Random size or spacing,
the placement check uses the smallest value in the corresponding range. The closed stroke-only shape then
uses the center of its alignment bounds.
