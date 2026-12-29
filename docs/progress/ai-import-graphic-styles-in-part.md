# Graphic styles that are read in part from `.ai` and EPS files

A style in the Graphic Styles list of a `.ai` or EPS with an effect, a fill or a stroke that VectorCraft doesn't read comes into the Graphic Styles panel, and into a graphic style library, with the rest of its appearance. Before, it was left out without a warning. A warning names the styles read in part and what each goes without: an effect by the title in the file, a fill, a stroke, a brush or an arrowhead. Another warning names the styles that are left out: those that the file doesn't define and those with none of their fills and strokes left. Each of these warnings names the first 20 styles and counts the rest. A style with a pattern that isn't read whole is still left out, with its own warning.

A style whose stroke has a Calligraphic or Art brush keeps it when the Brushes panel has the brush and the brush supports the settings the style gives it. If the brush is missing or those settings are unsupported, the stroke comes in without the brush and the warning names it.

A pattern in the version 7 form whose layers name RGB colors, or custom and process colors in the later operators (`Xa`, `Xx`, `Xk`), comes in as a pattern swatch. Tests: `crates/eps-read/src/import/ai/tests.rs`, `crates/eps-read/src/import/ai/style/tests.rs`.
