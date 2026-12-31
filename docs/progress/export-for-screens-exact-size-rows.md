Export for Screens and the Asset Export panel write a file for each raster size asked for, even when two sizes round
to the same suffix. PNG rows at 1.2341x and 1.2344x give `Artboard-1@1.234x.png` and `Artboard-1@1.234x-2.png`.
Before, the second file was left out. Rows write one file when they have the same format, suffix, options, and size
and use the same file name and folder. Equivalent scales and resolutions count as the same size (2x and 144 ppi).
A file counter in the name pattern (`####` with `counterPer: "file"`) gives each row its own file.

Tests include `distinct_exact_scales_with_the_same_label_export_two_files`,
`distinct_exact_widths_and_heights_with_the_same_label_export_separate_files`,
`distinct_exact_ppi_rows_keep_metadata_even_with_equal_pixel_dimensions`, and
`equivalent_scale_and_ppi_rows_still_export_one_file`.
