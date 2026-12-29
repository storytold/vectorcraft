# PDF 1.3 contour outlines and nested mesh plates

PDF 1.3 clips a contour image to the fill outline or to the outer edge of an outward gradient, also where the image is a [coarser one of the whole contour](large-fill-gradient-images.md). Parts narrower than a sample stay visible. PDF draws the image once for each part of a long outline. An outline that would need more than 128 parts stays whole, as other [long clipping paths](pdf-long-clipping-path-in-parts.md) do.

PDF 1.3 clips the image of an outward gradient to samples that are at least half covered, with a warning, when:

- the shape has more than 1,024 path elements,
- the outer edge has more than 65,000 path elements, or
- the outer edge cannot be worked out.

In PDF and EPS, gradient images of what the page shows extend at least one point and at least one sample past the page.

In overprinting brush art, the pieces of a mesh in an envelope, blend, or repeat set the plates for the whole mesh. They set every process plate where the art cannot be compared. All pieces of a mesh share one DeviceN space. In the tiles of an overprinting pattern, the pieces that a geometry effect cuts a mesh into set the plates for the whole mesh too, in PDF export and on composite printed pages. A page for In-RIP Separations converts the colors of the mesh with those of its pieces, and with Overprint Black its black pieces set only the black plate.

These rules are specific to this application.

Tests: `the_outermost_pixels_of_a_coarse_image_have_their_centers_off_the_page`, `the_pieces_of_a_mesh_in_an_envelope_set_the_plates_of_the_whole_mesh`, `the_pieces_of_a_mesh_in_other_live_art_knock_out`, `the_pieces_that_an_effect_cuts_a_mesh_into_set_the_plates_of_the_whole_mesh`, `recolored_mesh_pieces_name_their_mesh_in_its_new_colors`, `the_pieces_of_a_mesh_share_a_space_that_is_worked_out_once`, `a_contour_image_in_a_file_without_masks_is_drawn_for_each_part_of_a_long_outline`, `pdf13_contour_keeps_the_page_image_where_the_outline_of_its_cells_is_long`, `pdf13_contour_keeps_parts_narrower_than_half_a_cell`, `pdf13_contour_of_many_parts_takes_a_coarser_image_only_without_an_outline`.
