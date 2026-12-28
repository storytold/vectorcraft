The reason a document shows no font metric guides leaves the status bar when no canvas shows that document any more,
and comes back with the document. When another document on screen has no guides either, its reason stays. The message that the canvas could not draw a view goes when a later view is drawn,
also while the canvas is already on its way to another one. A message set or cleared after the status bar has drawn
shows without further input.
A command that is refused leaves the setting of a While Held key inverted until the key is let go.
Tests include `canvas::marks::tests::a_guide_error_goes_with_its_document` and
`shortcuts::switches::tests::a_refused_command_leaves_the_hold`.
Headline numbers unchanged.
