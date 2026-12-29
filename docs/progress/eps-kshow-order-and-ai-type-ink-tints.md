EPS import: what a `kshow` procedure draws lies over the letters also when the procedure moves off the baseline. Before, the letters covered it. A letter in a CMap that VectorCraft doesn't have now warns that it may show another character also when the procedure sets the null device after it, and type left out far off the page no longer gives that warning. The memory that `kshow` keeps for its letters counts until all of it is free.

`.ai` import, CMYK documents: a gradient stop at a tint of an ink defined in RGB shows the tint of the ink's RGB color when type has the ink as a spot color and a gradient mesh has a process color of the same name. The swatch was the type's spot ink, but the stop showed a CMYK tint.

Tests: `crates/eps-read/src/import/tests_type42.rs`, `tests_cid.rs`, `tests_memory.rs` and `ai/tests.rs`. The PICT test for a fill or stroke of a thousand copies in `crates/metafile/src/tests/pict_export.rs` now looks near both ends of what shows. Headline numbers unchanged.
