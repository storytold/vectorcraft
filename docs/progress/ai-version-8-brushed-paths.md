# Brushed paths in version 8 .ai files

A path with a Calligraphic or an Art brush in a version 8 `.ai` file opens as the path, with the brush on its stroke at the stroke's weight and color. The stroke keeps the path's own settings when the brush draws what the file shows. For a Calligraphic brush, these are diameter, roundness, angle and their variations. For an Art brush, these are width and colorization.

What the brush drew stays, and the import says so, when:

- the brush is a Scatter or Pattern brush;
- the path is dashed, flips its art or scales it proportionately;
- the Art brush spacing is nonzero;
- the path's settings can't be read, or the file doesn't hold the brush.

In those cases the path itself no longer opens as a thin line together with what its brush drew.

Art brushes that version 8 to 11 files write with 8 numbers open with their colorization, width, flips and Scale Proportionately. They used to open with the default settings.

Tests: `crates/eps-read/src/import/ai/tests.rs` and `crates/eps-read/src/import/ai/read/brushed_path.rs`.
