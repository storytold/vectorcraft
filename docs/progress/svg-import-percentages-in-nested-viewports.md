- SVG import reads art with lengths in percentages of the viewport the same way in each viewport that
  shows it, such as two nested `<svg>` elements of different sizes, or two `<use>` elements that show one
  `<symbol>`. A gradient with `color-interpolation="linearRGB"` mixes its colors in linear light, and the
  stops that stand for its midpoints (`data-vc-midpoint`) stay ordinary stops. In other gradients, moved
  midpoints come back. This covers linear and radial gradients, fills and strokes, and an object that takes
  the gradient from a `<use>`. Tests:
  `a_linear_rgb_gradient_mixes_in_linear_light_in_every_viewport`,
  `a_midpoint_comes_back_in_every_viewport` and `each_gradient_mixes_as_its_own_element_says` in
  `crates/svg/tests/it/gradients.rs`.
- Art in a group whose clip path has such lengths does not blend with the art below the group. Test:
  `art_in_a_group_svg_isolates_does_not_blend_with_the_art_below` in
  `crates/svg/tests/it/isolated_groups.rs`.
- Art with a link is drawn in each of these viewports, and keeps its link, when it also has a clip path or a
  `transform-origin` from a style sheet, including an `!important` rule. Test:
  `links_in_art_shown_in_viewports_of_two_sizes_are_kept` in `crates/svg/tests/it/links.rs`.
- Import reads the gradients, filters and clip paths of an SVG image from that image, also when the SVG
  around it has a gradient with the same id, and in each copy of a pattern that holds the image. Tests:
  `each_gradient_mixes_as_its_own_element_says`, `an_svg_image_is_isolated` and
  `an_inner_glow_filter_in_box_units_reopens_live_on_each_object`.
- The limit on the elements of an SVG counts a pattern, gradient, mask, clip path or filter with percentages
  once for each size of viewport that shows it. When the file gives these sizes in percentages or in units of
  the font size, or when rounding can change them, it counts once for each viewport, or for each use if a
  viewport is inside a pattern, mask, clip path, marker or filter or the file has an `<feImage>`. Tests:
  `a_resource_with_a_percentage_counts_for_each_size_of_viewport`,
  `percentages_count_wherever_they_are` and `percentages_elsewhere_do_not_count` in
  `crates/svg/src/import/circles/viewports.rs`.
- Not yet: in the second viewport, the swatch of such a pattern and the clipping path of such a group have a
  name like `pattern1` or `clipPath1` instead of their id. When two linked gradients share their stops and
  only one of them is `linearRGB`, that one mixes its colors in display RGB for an object where import cannot
  tell which of the two it has.
