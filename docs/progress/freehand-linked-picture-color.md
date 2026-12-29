# Linked pictures in FreeHand drawings take the color the drawing gives them

A linked file with black-and-white or gray pixels takes the color and the see-through white the FreeHand drawing gives
it on the first read. This can happen on open, place, export, Update Links, or Relink. The placeholder keeps the color
until the file is read. A color file keeps its own colors. A gray file with an alpha channel can take a spot color, black,
or white. It leaves off other colors with a warning. A file with a palette of grays or a gray PSD with pixels stored in
RGB keeps its own look. The reply warns if it leaves off see-through white or a color other than black. These rules apply
to any linked image with a color set before its file is first read.
Tests: `crates/import/src/freehand.rs`, `crates/engine-tests-files/src/cmd/fileio/tests_freehand.rs`,
`crates/engine/src/tests/link_paths.rs`. Headline numbers unchanged.
