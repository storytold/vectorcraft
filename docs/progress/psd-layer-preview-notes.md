- A PSD with a layer for every object (`maxEditability`) notes a linked image drawn from its preview also
  when the image is at no opacity, because its layer holds the preview's pixels. Test:
  `a_psd_notes_a_missing_image_at_no_opacity_in_a_layer_of_its_own` in
  `crates/engine-tests-files/src/tests/links.rs`.
