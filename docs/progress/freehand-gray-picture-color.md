# Black-and-white and gray pictures in FreeHand drawings keep their color

A black-and-white or gray picture stored in a FreeHand drawing opens in the color the drawing gives it, black included,
and Fill can change that color. Its white is see-through when the drawing has Transparent on for the picture, so the art
below shows through, and solid white when it is off. Before, such a picture opened in black or gray on solid white, with a
warning that its color was left off. The size and place of the picture stay the same. A picture with an alpha channel takes
only black or white, and another color is left off with a warning. An animated picture with a palette of grays and a picture
the drawing only links to keep their own look, with a warning when the drawing gives them see-through white or a color other
than black. Color pictures keep their own colors.
Tests: `crates/engine/src/cmd/fileio/freehand.rs`, `crates/freehand/src/tests.rs`. Headline numbers unchanged.
