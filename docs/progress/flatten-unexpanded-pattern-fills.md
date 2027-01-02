# See-through pattern fills that cannot be expanded are flattened

Exports to files without transparency (PDF 1.3, PDF/X-1a and PDF/X-3, EPS and PostScript) expand a pattern fill into its tiles when they hold art with transparency. Some fills stay a pattern: a rotated, flipped or stretched pattern whose tile holds a raster effect, a 3D effect or a symbol, and a fill whose tiles would make too many objects. When such a fill was the only transparency in the document, nothing was flattened and the file kept the transparency in its tiles.

These fills now count as transparency, so they are flattened with the art under them.

EPS and PostScript draw a fill of more than 250,000 tile positions, or of tiles that hold more than 10,000,000 objects and points, in one color with a warning. They still do that when nothing else in the document is flattened, also when the tiles hold symbols, whether the symbols or the art beside them are see-through. On a separation plate, the writer can leave such a fill out instead of drawing it in one color. A fill of no more than 250,000 tile positions whose tiles hold too much as a whole is flattened when those on a page fit. So is a fill whose pattern an effect moves or scales, and one in a live object or in a group or layer with an effect that changes its shape: their tiles are not measured where they are drawn.

A PostScript print job now also reports that transparency is flattened when it flattens a fill that could not be expanded.

Tests: `crates/engine/src/tests/legacy_ai.rs`, `crates/engine/src/cmd/fileio/tests_eps.rs`, `crates/engine/tests/reader_growth/writers.rs`.
