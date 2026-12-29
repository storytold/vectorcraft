# PDF export: spot gradients over other brush art

In the art of an overprinting brush stroke, or in overprinting pattern tiles that are written one by one, a gradient or gradient mesh with a spot ink that covers other art sets every process plate beside its spot inks. The process inks of the art below do not show through it. It also knocks out the process inks below the stroke or fill, with a warning, as a gradient of process colors does there.

This applies to shadings, gradient images, gradients along or across a stroke, and the flat pieces of a mesh with see-through points. A gradient that is set to overprint itself, or whose stroke or tiles have no gradient over other art, is written in only its own inks.

A gradient is written in process colors, with a warning, where one color space can't hold its spot inks and the process inks: in PDF/A, and in a file up to PDF 1.4 with more than four spot inks in the gradient. In a composite print job, and along or across a stroke, this also applies to a gradient of a spot ink that is named for a process ink. A spot ink of earlier art still prints through a gradient that covers it.

These rules are specific to this application.

Tests: `spot_gradients_and_meshes_over_other_brush_art_set_every_process_plate`, `spot_gradients_that_cover_no_brush_art_or_overprint_keep_the_inks_below`, `spot_gradients_and_meshes_over_other_brush_art_are_in_process_colors_in_pdf_a`.
