Align by Optical Center treats a scatter brush stroke as drawing nothing when the brush's artwork has
no geometric bounds. The placement check uses the path length only when the object, the brushed stroke,
and every enclosing group or layer have no visible effects. In that case, the brush also contributes no
paint when the first copy falls past the end of the path. For Random size or spacing, the placement check
uses the smallest value in the corresponding range. A closed stroke-only shape whose stroke leaves no paint
uses the center of its alignment bounds.
