With Copy Fonts on, File › Package copies fonts used on the placed pages of each linked PDF, `.ai` or EPS file.
It includes fonts from PDF, `.ai` and EPS files placed by that file's art, symbols, patterns, brushes and graph
designs, up to eight files deep, when the placed file holds their bytes or Package finds them through its links.
Package skips font collection for a nested file that the placed file keeps only as a preview.
Tests are in `crates/engine/src/tests/package.rs`.
