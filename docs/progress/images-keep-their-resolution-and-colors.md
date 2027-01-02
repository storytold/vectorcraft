- The images that Rasterize, Crop Image, Expand Appearance and Flatten Transparency draw declare the
  resolution they are drawn at, and so do their opacity masks. Place with Replace on such an image sizes the
  new art by that resolution. Tests: `drawn_images_declare_their_resolution` in
  `crates/engine-tests-files/src/tests/rastersettings.rs`,
  `replacing_a_rasterized_or_cropped_image_keeps_its_size` and
  `a_crop_fitted_to_its_box_declares_the_resolution_of_its_pixels` in
  `crates/engine-tests-files/src/tests/place.rs`, and `a_resampled_or_drawn_crop_declares_its_resolution` in
  `crates/engine/src/cmd/addons/image/mask/tests.rs`.
- An image whose RGB or gray ICC profile has no table for the intent in use converts through the perceptual
  table of that profile. This covers HEIC, JPEG 2000, PSD, PNG, JPEG and TIFF images, Color Mask, gradient
  meshes made of an image, SVG export and PDF export. A HEIC file whose ICC profile converts nothing is read
  by its color description. Tests:
  `a_profile_without_a_table_for_the_intent_converts_with_its_perceptual_one` and
  `a_perceptual_table_alone_leaves_the_destination_the_intent_asked_for` in
  `crates/color/src/cms/tests_icc.rs`, `a_profile_with_a_perceptual_table_alone_is_stored_and_shown` and
  `a_profile_that_converts_nothing_leaves_the_color_description` in `crates/import/src/tests_heifread.rs`, and
  `a_profile_that_cannot_be_stored_converts_the_files_numbers` in `crates/import/src/tests_heifread.rs` and
  `crates/import/src/tests_jp2read.rs`.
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
- Not yet: a CMYK profile with perceptual tables alone is not used for a CMYK image, and the preview of a linked
  DCS file keeps the colors it was made in after another profile is assigned.
