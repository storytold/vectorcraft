# Saving over a `.ai` or EPS file that opened with something left out

When a `.ai` or EPS file opens with a warning that something was left out, a save or export to the file's own path needs `acknowledgeLoss: true`, and the desktop app asks first. This now holds for:

- tab stops, fonts, kerning, linked type areas and type paints past VectorCraft's limits;
- Kinsoku and Mojikumi sets, the Line Breaking setting and the Japanese layout rules of type;
- images, shadings, patterns, 9-slice guides and older text that can't be read;
- swatch names that were shortened, and links of gradient meshes and placed PDFs to swatches past a limit;
- a PDF or picture in placed art that can't be read;
- a `.ai` file that was read up to an error, that opens as its preview, or whose editing data is damaged or older than its artwork, as for EPS.

A tab definition of older type with more than 1,024 stops now gives the warning about tab stops. This is VectorCraft's own rule.

Before, a save over such a file lost these parts without asking. Tests: `crates/eps-read/src/import/native/slots.rs`, `crates/eps-read/src/import/ai/tests.rs` and `crates/engine/src/tests/library_notes.rs`.
