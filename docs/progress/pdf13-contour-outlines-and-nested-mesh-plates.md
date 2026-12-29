# PDF 1.3 contour outlines and nested mesh plates

PDF 1.3 clips a contour image to the fill outline or to the outer edge of an outward gradient. Parts narrower than a sample stay visible. PDF draws the image once for each part of a long outline.

For an outward gradient on a shape with more than 1,024 path elements, PDF 1.3 clips the image to samples that are at least half covered and gives a warning.

In PDF and EPS, gradient images of what the page shows extend at least one point and at least one sample past the page.

In overprinting brush art, the pieces of a mesh in an envelope, blend, or repeat set the plates for the whole mesh. They set every process plate where the art cannot be compared. All pieces of a mesh share one DeviceN space.

These rules are specific to this application.

Tests: `the_outermost_pixels_of_a_coarse_image_have_their_centers_off_the_page`, `the_pieces_of_a_mesh_in_an_envelope_set_the_plates_of_the_whole_mesh`, `the_pieces_of_a_mesh_in_other_live_art_knock_out`, `the_pieces_of_a_mesh_share_a_space_that_is_worked_out_once`, `a_contour_image_in_a_file_without_masks_is_drawn_for_each_part_of_a_long_outline`, `pdf13_contour_keeps_the_page_image_where_the_outline_of_its_cells_is_long`, `pdf13_contour_keeps_parts_narrower_than_half_a_cell`, `pdf13_contour_of_many_parts_takes_a_coarser_image_only_without_an_outline`.
