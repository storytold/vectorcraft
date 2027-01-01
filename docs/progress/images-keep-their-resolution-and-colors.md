- The images that Rasterize, Crop Image, Expand Appearance and Flatten Transparency draw declare the
  resolution they are drawn at, and so do their opacity masks. Place with Replace on such an image sizes the
  new art by that resolution. Tests: `drawn_images_declare_their_resolution` in
  `crates/engine-tests-files/src/tests/rastersettings.rs`,
  `replacing_a_rasterized_or_cropped_image_keeps_its_size` and
  `a_crop_fitted_to_its_box_declares_the_resolution_of_its_pixels` in
  `crates/engine-tests-files/src/tests/place.rs`, and `a_resampled_or_drawn_crop_declares_its_resolution` in
  `crates/engine/src/cmd/addons/image/mask/tests.rs`.
- Colors convert out of an RGB, gray or CMYK ICC profile and into it with its perceptual table when it has none
  for the intent in use, and black point compensation leaves out that side. Without a perceptual table too, an
  RGB or gray profile converts with its colorants and curves, and the compensation uses the black of those
  (`an_rgb_destination_without_a_table_for_the_intent_converts_with_its_colorants`). This covers HEIC, JPEG 2000, PSD,
  PNG, JPEG and TIFF images, Color Mask, gradient meshes made of an image, SVG export and PDF export, and the
  profiles of Color Settings, of a document and of an output. A CMYK image shows its inks through a profile
  that has tables from inks to colors alone. A HEIC file whose ICC profile converts nothing is read by its
  color description. Tests: `a_profile_without_a_table_for_the_intent_converts_with_its_perceptual_one`,
  `a_perceptual_table_alone_leaves_the_destination_the_intent_asked_for`,
  `each_direction_of_a_profile_has_the_table_order_of_the_icc_specification`,
  `compensation_leaves_out_a_perceptual_table_in_place_of_another` and
  `a_cmyk_profile_without_colorimetric_tables_is_used_and_names_them` in
  `crates/color/src/cms/tests_icc.rs`, `a_profile_with_a_perceptual_table_alone_is_stored_and_shown` and
  `a_profile_that_converts_nothing_leaves_the_color_description` in `crates/import/src/tests_heifread.rs`, and
  `a_profile_that_cannot_be_stored_converts_the_files_numbers` in `crates/import/src/tests_heifread.rs` and
  `crates/import/src/tests_jp2read.rs`.
- PDF export, print and separations warn of a CMYK output profile without an `A2B1` or `B2A1` table, which the
  colorimetric intents need. Tests: `an_export_names_a_cmyk_output_profile_without_colorimetric_tables` in
  `crates/pdf/src/tests/output.rs`, `a_print_job_names_a_cmyk_output_profile_without_colorimetric_tables` in
  `crates/pdf/src/tests/print.rs`, and
  `an_export_names_the_cmyk_output_profile_of_an_image_without_a_colorimetric_table` and
  `a_print_job_names_the_cmyk_output_profile_of_an_image_without_a_colorimetric_table` in
  `crates/pdf/src/tests/cmykimages.rs`. This includes an image in an opacity mask that the output reads through
  its profile, and an image whose spot plates composite PostScript prints in process colors. Tests:
  `a_print_job_names_the_incomplete_profile_of_an_image_in_an_opacity_mask` in
  `crates/pdf/src/tests/cmykimages.rs` and
  `composite_postscript_names_the_profile_of_image_plates_in_process_colors` in
  `crates/eps/src/print/tests.rs`.
- A spot plate of a PSD image that is written in process inks takes the color of its swatch into the profile of
  the image with the intent in use, or with relative colorimetric when the profile takes no colors with that
  intent. This covers PDF export, flattening and plates. If the profile takes colors with neither intent, PDF
  export and plates read the image's inks in the document's CMYK space, with a warning. Tests:
  `an_export_keeps_the_profile_of_a_psd_that_takes_the_color_of_its_spot_ink` and
  `plates_of_a_psd_mix_its_spot_ink_into_a_profile_that_takes_colors` in `crates/pdf/src/tests/cmykimages.rs`, and
  `the_process_art_of_a_separated_image_keeps_a_profile_without_a_table_for_the_intent` in
  `crates/engine/src/cmd/rasterfx/spots_tests.rs`.
- A save, a package and a Data Recovery copy store the preview of a linked CMYK image in the colors that the
  document shows its inks in, also after another profile is assigned. SVG import makes such a preview for the
  CMYK images an SVG links to. Tests: `a_save_stores_the_preview_of_a_linked_image_in_the_assigned_profile` in
  `crates/engine/tests/color_settings.rs`,
  `a_copy_of_a_document_stores_a_linked_preview_in_its_present_colors` in `crates/engine/src/cmd/links.rs` and
  `a_linked_cmyk_image_has_a_preview_in_the_colors_of_its_inks` in `crates/svg/src/import/importer.rs`.
- Convert to Indexed Color takes CMYK images of 32-bit and 64-bit samples. The Edit Colors commands stop with an
  error when there is not enough memory for the alpha of a CMYK TIFF beside its inks. Tests:
  `convert_to_indexed_color_takes_a_cmyk_image_of_deep_samples` and
  `a_cmyk_image_without_room_for_its_alpha_is_an_error` in `crates/engine-tests-paint/src/tests/editcolors.rs`.
- Not yet: a PSD file with spot plates doesn't use an embedded CMYK profile that has tables from inks to colors
  alone, and the preview of a linked DCS file keeps the colors it was made in after another profile is assigned.
