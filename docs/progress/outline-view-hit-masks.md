# Outline view hit masks

Outline selection follows the contours of ordinary clipped artwork, including
placed repeat copies and symbol art outside their masks. Source anchor visibility,
ancestor clipping queries and view-aware marquee selection follow the displayed
clipping state. Marquees also touch the exposed contours of blends and envelopes.
Template layers retain their masks, with the live effects of those masks, unless a
non-template sublayer has Preview off. In Preview, clicks and marquees reach the
exposed contours of a layer inside symbol art whose Preview is off. Live glyph clip
boxes remain effective. Converted outlines carry their source marks through
evaluation, and nested symbol type ID collisions follow the renderer's fallback.
Repeat reach uses the existing layout and placement selection. Ordinary symbol
admission reuses a bounded classification of unchanged symbol art. The reach of a
symbol made of plain objects is found without placing it, and the reach of other
symbols is measured once for copies that are only moved, under a work allowance of its
own. Outline view also reaches symbol art whose clipping path leaves no region.

Focused regressions cover exposed contours, retained glyph masks, selection
boundaries, symbol classification invalidation and the work allowance for distant
hovers and instances, including a 6,400-copy repeat. See the pull request validation for the
regression results and broader document checks.
