# Linked gray PSDs and TIFFs in FreeHand drawings

These linked files are stored in gray, and follow the rules for gray files in
[linked pictures in FreeHand drawings](freehand-linked-picture-color.md):

- A gray PSD with 8 or 16 bits a channel and a gray ICC profile that can be used. It follows the rules for gray files with
  an alpha channel when it has transparency.
- A gray TIFF with 32-bit offsets, 8 or 16 bits a channel and extra channels. It is stored with 8 bits a channel.
- A gray BigTIFF with 8 or 16 bits a channel and extra channels. Its gray samples and its alpha keep their depth.

Both kinds of TIFF follow the rules for gray files with an alpha channel when one of the extra channels is the alpha.

Other gray PSDs and files with a palette of grays have pixels stored in RGB. They keep their own look, with a warning
when see-through white, a spot color, or a color other than black is left off.

Tests: `a_linked_gray_picture_with_an_alpha_channel_leaves_the_color_off_with_a_warning` and
`a_linked_gray_picture_takes_the_see_through_white_of_the_drawing_and_a_color_one_does_not` in
`crates/engine-tests-files/src/cmd/fileio/tests_freehand.rs`, and `a_gray_bigtiff_with_alpha_keeps_its_depth` in
`crates/engine-tests-files/src/cmd/fileio/tests.rs`.
