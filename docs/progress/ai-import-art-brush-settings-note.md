# Notes for Art brushes that open without their settings

A `.ai` or EPS whose editing data has an Art brush with settings VectorCraft can't read opens with a note that counts such brushes. The note covers a width, a spacing or an adjustment that isn't read, Scale Proportionately together with Stretch Between Guides, guides that leave no art between them, and brushes in the older form of the object whose numbers aren't those of the default settings. The brushes still open with their art, as before. Tests: `crates/eps-read/src/import/ai/tests.rs`.
