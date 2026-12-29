# Map Art preview bounds

The unrotated Map Art preview paints the symbol using its actual artwork bounds,
including centered and translated bounds. The logical transform box stays
centered on the surface; its offsets and Scale to Fit calculations keep their
existing meaning.

The regression tests open the real Map Art page with independently identified
synthetic symbols and inspect the uploaded preview image in each quadrant, as
well as the displayed transform box's center.
