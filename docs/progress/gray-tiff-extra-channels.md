# Gray TIFFs with extra channels keep their gray pixels

A gray TIFF with 32-bit offsets and an alpha channel or other extra channels opens, places, links and imports from SVG
as an 8-bit gray image, with alpha when one of the channels is the alpha. It keeps the gray ICC profile its file embeds, and a fill can
color it. A 1-bit TIFF compressed with CCITT Group 3 imports from SVG as gray too. The saved preview of a linked gray image
with clear pixels is gray, so it shows the color of the image while the file is missing. Printing no longer warns of the
color that a hidden image leaves off. Tests: `a_gray_tiff_with_extra_channels_is_stored_as_gray_with_its_profile`,
`fill_colors_a_placed_gray_tiff_with_an_extra_channel`, `gray_and_fax_tiffs_are_stored_as_gray`,
`the_preview_of_a_gray_image_with_clear_pixels_stays_gray`, `printing_does_not_warn_of_the_color_of_a_hidden_picture`.
Headline numbers unchanged.
