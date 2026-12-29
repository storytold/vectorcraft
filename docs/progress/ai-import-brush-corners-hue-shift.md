# Pattern brush corners and Hue Shift from `.ai` and EPS files

A `.ai` or EPS whose editing data has a Pattern brush with different art in its two corner slots, or in only one of them, opens with that brush in the Brushes panel instead of leaving it out (#16402). The second slot is the [outer corner tile and the third the inner corner tile](https://helpx.adobe.com/illustrator/using/brushes.html), and a corner whose slot is empty has no tile. A Pattern brush in the newer form of the object also keeps Tints and Shades.

A Scatter, Art or Pattern brush in Hue Shift keeps it with its gray, CMYK or RGB key color. The editing data of a saved `.ai` holds Scatter and Art brushes in Hue Shift with such a key color too. Paths with an Art brush in Hue Shift open as their drawn look. Tests: `crates/eps-read/src/import/ai/tests.rs`, `crates/eps/src/ai_editing/tests.rs`.
