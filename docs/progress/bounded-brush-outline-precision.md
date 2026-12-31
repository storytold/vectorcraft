# Bounded outline precision for placed brush strokes

Calligraphic and bristle strokes can generate finer guide curves, round caps
and corner fans for enlarged placement. The brush uses its stored-resolution
outline across the whole stroke if the finer outline exceeds its anchor
allowance. This provides the geometry used by the canvas and export follow-ups.
