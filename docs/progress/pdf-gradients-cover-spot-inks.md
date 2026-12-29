# PDF export: gradients cover the spot inks of other brush art

In the art of an overprinting brush stroke, or in overprinting pattern tiles that are written one by one, a gradient or gradient mesh over art with spot inks sets the plates of those inks at 0%, so that the art does not show through it. This applies to gradients and meshes of process colors and of spot inks. Their color space has the four process inks, their own spot inks, and the spot inks of the covered art, and their RGB and Lab colors are written in CMYK. The spot inks below the stroke or fill are knocked out too, with a warning.

The spot inks are found in the solid colors, gradients, meshes, patterns, symbols, brushes, images, type and effect settings of the covered art. Art in Registration counts as every spot ink of the document. When the art can't be compared by the boxes of its objects, all of it counts as covered. All gradients of one stroke or fill that do not overprint on their own set the same plates, as they do for the process inks.

The covered spot inks still print through the gradient, with a warning, in a PDF/A file, for a contour gradient, and for an image in RGB colors. RGB and Lab colors along or across a stroke, and in a composite print job, have the same limit. When the covered inks don't all fit in one color space, the first ones that fit are set. When they don't fit in the largest image, the image has only the gradient's own inks.

The size check of a gradient image counts four inks, not five, for a spot ink that is named for a process ink.

Art at 0% object opacity still counts for overlap and adds no inks. Brushes that keep their own colors contribute the inks of their artwork. Effect settings contribute inks through swatch links. A solid-colorized image counts the spot ink it is drawn in. Separated images contribute inked spot plates when those plates are eligible for export, including spot channels written over a PSD's process image. The scan tracks the first 127 spot inks individually and treats any further spot inks as one set.

These rules are specific to this application.

Tests: `gradients_and_meshes_over_other_brush_art_cover_its_spot_inks`, `rgb_gradients_over_other_brush_art_cover_its_spot_inks`, `a_covering_gradient_names_the_spot_inks_of_the_art_it_covers`, `a_covering_gradient_names_the_inked_spot_plates_of_an_image`, `a_perceptual_gradient_over_a_spot_ink_is_a_shading`, `covered_spot_inks_that_a_gradient_can_not_name_are_reported`, `a_covering_gradient_in_pdf_1_4_names_at_most_four_spot_inks`, `a_covering_gradient_image_at_the_size_limit_keeps_its_ink`, `spot_gradients_over_art_in_inline_tiles_and_on_strokes_set_every_process_plate`, `a_covering_gradient_of_an_ink_named_for_a_plate_prints_in_process_colors_in_a_composite`, `a_spot_gradient_in_a_cell_that_knocks_out_keeps_its_separation`.
