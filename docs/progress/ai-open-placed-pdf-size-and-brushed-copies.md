# Placed PDFs past their page and brushed paths with Transform copies in `.ai` files

- A PDF placed in a `.ai` file whose art reaches past the PDF's page opens at the size the file states, clipped to the page. Before, art measured without the page was scaled as if it filled the page.
- A path with a Calligraphic or Art brush and a Transform effect that makes copies opens as the path with its brush and its effect when its drawn look holds every copy. Before, it opened as plain art. In an opacity mask, as part of a compound path, in a brush's art or beside a stroke with an arrowhead it still opens as plain art, and so does a path whose copies need more work than the limit for one path. The comparison with the drawn look, and its limits, are VectorCraft's own rules.

Saving a `.ai` file writes a brushed path with such a Transform as before, without the live effect.

Tests: `crates/eps-read/src/import/ai/tests.rs`.
