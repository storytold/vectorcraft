SVG import reopens a Feather filter that fades with raw alpha as a live Feather over opaque art. Over art that holds a filter, it does so when the filter ends with its silhouette clip and no earlier effect in the list painted a silhouette.

The importer keeps the SVG graph of a shadow or glow whose color matrix boosts the alpha of a silhouette, unless the silhouette is solid and not blurred. A color matrix that works in linear RGB gives the live shadow or glow the color it draws in sRGB. When the graph can't be kept, import approximates a color matrix boost at full opacity, except on a normalized silhouette, and a warning says that the filter is approximated.

In an SVG shown as an image, one of the usual filters with a step that cuts its result becomes its live effect without the cut, with a warning.

The filters that export writes are described in [Feather and Inner Glow in SVG](svg-export-feather-inner-glow.md), and the art they follow in [glow and Feather follow the drawn art](svg-glow-and-feather-follow-drawn-art.md). Tests: `boosted_silhouettes_and_dilated_shadows_stay_filters`, `a_shadow_painted_by_a_matrix_has_the_color_the_filter_draws` and `a_filter_with_a_step_that_cuts_the_art_stays_a_filter` in `crates/svg/tests/it/import_live.rs`.
