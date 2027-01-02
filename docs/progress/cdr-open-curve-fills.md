Open curves of `.cdr` drawings show their fills only when the drawing shows the fills of open curves.
Otherwise the curve keeps its fill as a hidden one in the Appearance panel, where Show All Hidden
Attributes shows it. In a drawing that doesn't say whether it shows these fills, such as one of a
version before 15, they are hidden too, and the import warns when it hides one. A path that also has a
closed part shows its fill, and so do the open curves of vector patterns and of `.cmx` files. File ›
Place follows the same rule.

When a blend's steps show a fill that an open curve hides, the blend uses a hidden copy of the curve
with the fill visible, and the original curve opens beside the blend. Tests are in
`crates/import/src/cdr/shapes.rs`, `crates/import/src/cdr/blends.rs`,
`crates/import/src/cdr/vector_tiles.rs` and `crates/import/src/tests_cdr.rs`.
