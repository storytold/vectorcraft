# Graphic styles that are read in part from `.ai` and EPS files

A style in the Graphic Styles list of a `.ai` or EPS with an effect, a fill or a stroke that VectorCraft doesn't read comes into the Graphic Styles panel, and into a graphic style library, with the rest of its appearance. Before, it was left out without a warning. A warning names each such style and what it goes without: an effect by the title in the file, a fill, a stroke, a brush or an arrowhead. Another warning names the styles that are left out: those that the file doesn't define and those with none of their fills and strokes left. A style with a pattern that isn't read whole is still left out, with its own warning.

A style whose stroke has a Calligraphic or Art brush keeps the brush, with the settings that the style gives it, when the Brushes panel has that brush. Otherwise the stroke comes in without a brush.

A pattern in the version 7 form whose layers name RGB colors, or custom and process colors in the later operators (`Xa`, `Xx`, `Xk`), comes in as a pattern swatch. Tests: `crates/eps-read/src/import/ai/tests.rs`, `crates/eps-read/src/import/ai/style/tests.rs`.
