# Limit on the art of one brush stroke

Art, Calligraphic, Bristle, Scatter and Pattern brush strokes have a limit of 2,000,000. Each piece counts its anchors or
its objects, whichever is greater. The last piece is made whole. Art of more than 10,000 objects is
placed on the whole path while it fits the limit. The commands that expand or rasterize art, exports and prints warn when a
stroke is cut there. AI, AIT and EPS saves report cuts in drawn brush art. SVG reports cuts in the artwork it writes.
Cached raster effects, pattern tiles and brush art count their cuts again each time they are drawn. The canvas draws the cut stroke without a message.
Measuring brush art or searching it for blending counts no cut, so an export of selected artboards does not
warn about a stroke that is outside them. PDF, EPS, EMF, WMF and PICT files prepare the raster effects of the whole
document. When that cuts a stroke, the art that reaches the chosen artboards is prepared again to tell whether it is there.
A symbol, or a group with an effect, that reaches an artboard counts whole. Save for Web draws only the
exported slices again, so a cut stroke in a symbol without a raster effect does not count for a slice that shows
only other objects of it. A slice close to the stroke can still count it, as drawing leaves room for brush art.
A print of selected artboards can still warn about a cut stroke with a raster effect outside them.

Tests include
`a_calligraphic_stroke_stops_at_the_limit_on_anchors`, `contours_drawn_one_by_one_share_the_limit_on_anchors`,
`art_of_many_objects_is_placed_on_the_whole_path`, `objects_without_anchors_count_toward_the_limit_of_a_stroke`,
`a_callers_limit_counts_no_cut_stroke`, `refined_outlines_count_their_anchors`,
`a_corner_tile_that_covers_the_path_cuts_no_stroke`, `a_contour_too_short_for_a_copy_cuts_no_stroke`,
`a_contour_too_short_for_a_bristle_strand_cuts_no_stroke`, `print_reports_a_cut_brush_stroke`,
`commands_that_outline_strokes_report_a_cut_brush_stroke`, `a_cut_brush_stroke_is_reported_for_the_images_that_show_it`,
`expanding_a_brush_stroke_past_its_limit_warns`, `ai_and_ait_saves_report_brush_cuts_on_pdf_pages`,
`eps_saves_and_exports_report_brush_cuts_once`, `legacy_ai_saves_and_exports_report_brush_cuts_once`,
`cached_pixel_effects_replay_brush_cuts`, `selected_svg_artboards_report_only_their_cut_brush_strokes`,
`svg_reports_brush_cuts_when_raster_padding_reaches_the_artboard`, `svg_reports_a_cut_live_brush_stroke`,
`partial_web_slices_report_only_their_cut_brush_strokes`, `slice_measurement_restores_brush_cut_count`,
`partial_web_slices_report_only_the_cut_brush_strokes_they_show_of_a_symbol`,
`files_of_one_artboard_report_only_its_cut_brush_strokes_with_effects`,
`prepared_brush_cuts_count_over_the_regions_only`, `checking_an_export_warning_counts_no_cut_brush_stroke`,
`pattern_tiles_replay_brush_cuts_when_cached`, `kept_brush_art_counts_its_cut_again`,
`measuring_brush_art_counts_no_cut`, `flatten_warning_overlap_counts_no_cut_brush_stroke`,
`a_search_of_brush_art_counts_no_cut_stroke`, `each_export_reports_a_cut_brush_stroke_once`,
`each_export_reports_a_cut_brush_stroke_in_a_symbol_once`,
`each_export_reports_a_cut_brush_stroke_in_a_pattern_tile_once` and
`scatter_stops_after_the_first_refused_copy`.
