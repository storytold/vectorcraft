- SVG import shows nothing for a `<use>` of a `<symbol>` or an `<svg>` whose width or height is
  zero, for a nested `<svg>` of zero size, and for an empty `viewBox`. What such an `<svg>` defines
  can still be used, except in a copy whose elements nest too deeply, which is left out with a warning.
  A nested `<svg>` of zero size is shown, with a warning, when it is in an XML entity, and may be
  shown, with a warning, when an `!important` `display` rule applies to it in a style sheet that can't
  be moved into the elements. Tests: `a_use_of_zero_size_shows_nothing` and
  `a_nested_svg_of_zero_size_shows_nothing` in `crates/svg/tests/it/import_linked_uses.rs`.
- An SVG filter holds images whose data URLs take up to 1 MB, beside 64 KB for the rest of its code.
  Apply SVG Filter shows `picture-1`, `picture-2` and so on in the code in place of long data URLs.
  Tests: `a_filters_images_have_their_own_size_limit` in `crates/effects/src/svg_filter/tests.rs`,
  `a_filter_keeps_a_large_embedded_picture` in `crates/svg/tests/it/import_details.rs`,
  `a_filter_with_a_long_picture_is_kept_everywhere` in `crates/engine-tests-paint/src/tests/svgfilter.rs`,
  `editing_a_filter_with_a_long_picture_keeps_the_picture` in `crates/ui-egui/src/dialogs/svg_filter.rs`.
