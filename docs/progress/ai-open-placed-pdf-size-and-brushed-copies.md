# Placed PDFs past their page and brushed paths with Transform copies in `.ai` files

- A PDF placed in a `.ai` file whose art reaches past the PDF's page opens at the size the file states, clipped to the page. Before, art measured without the page was scaled as if it filled the page.
- The images of the PDFs placed on layers and in patterns are kept past 256 MB together only while the computer has 512 MB of memory to spare. A PDF past that is left out with a warning and the rest of the file opens. An image that the document already has, as in a symbol, needs no more memory. Where the free memory isn't known, as in the web app, all of them are kept.
- A path with a Calligraphic or Art brush and a Transform effect that makes copies opens as the path with its brush and its effect when its drawn look holds every copy. Before, it opened as plain art. It still opens as plain art in an opacity mask or with one, as part of a compound path, in a brush's art, with a gradient, a pattern, a stroke whose variable width is one centered array or dashes aligned to corners, beside a stroke with an arrowhead, or when its brushed stroke is hidden. So does a path whose copies need more work than the limit for one path. The comparison with the drawn look, and its limits, are VectorCraft's own rules.

Saving a `.ai` file writes a brushed path with such a Transform as before, without the live effect.

Tests: `crates/eps-read/src/import/ai/tests.rs` and `crates/eps-read/src/import/ai/read/ops.rs`.
