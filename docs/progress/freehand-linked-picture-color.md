# Linked pictures in FreeHand drawings take the color the drawing gives them

A linked file with black-and-white or gray pixels takes the color and the see-through white the FreeHand drawing gives
it on the first read. This can happen on open, place, export, Update Links, or Relink. The placeholder keeps the color
until the file is read. A color file keeps its own colors. A gray file with an alpha channel can take a spot color, black,
or white. It leaves off other colors with a warning. A gray PSD with 8 or 16 bits a channel and a gray ICC profile that can be
used is stored in gray, and so is a gray TIFF with 32-bit offsets and extra channels. Both follow the rules for gray files,
with an alpha channel when the PSD has transparency or an extra channel of the TIFF is its alpha. Files with a palette of
grays, other gray PSDs, and gray BigTIFFs with extra channels
have pixels stored in RGB. They keep their own look, with a warning when see-through white, a spot color, or a color
other than black is left off. These rules apply to any linked image with a color set before its file is first read.
Tests: `crates/import/src/freehand.rs`, `crates/engine-tests-files/src/cmd/fileio/tests_freehand.rs`,
`crates/engine/src/tests/link_paths.rs`. Headline numbers unchanged.
