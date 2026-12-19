# Outline view hit masks

Outline selection follows the contours of ordinary clipped artwork, including
placed repeat copies and symbol art outside their masks. Source anchor visibility,
ancestor clipping queries and view-aware marquee selection follow the displayed
clipping state. Template layers retain their masks unless a non-template sublayer
has Preview off. Live glyph clip boxes remain effective. Converted outlines carry
their source marks through evaluation, and nested symbol type ID collisions follow
the renderer's fallback. Repeat reach uses the existing layout and placement
selection. Ordinary symbol admission reuses a bounded classification of unchanged
symbol art.

Focused regressions cover exposed contours, retained glyph masks, selection
boundaries, symbol classification invalidation and the work allowance for distant
hovers, including a 6,400-copy repeat. See the pull request validation for the
regression results and broader document checks.
