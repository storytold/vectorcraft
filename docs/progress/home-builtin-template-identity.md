# Home template identity

Home's built-in template cards resolve their caption, page preview and activation
from the built-in preset category. A Saved preset with the same name remains
available through the ordinary Saved-first preset lookup without replacing the
Home card.

The regression tests render the A4 card and activate it with a conflicting Saved
preset, checking both the displayed page details and the resulting document's
size, units and colour mode.
