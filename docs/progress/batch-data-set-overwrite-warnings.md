A batch over data sets warns about more steps that write one file for all of them, and Action Studio follows what a batch takes out of the selection.

- `action.batch` warns about a Save Color Table or Unembed step with a `path`, a Compare with Image step with a `diffPath` and a Package step with a `folder`. A package named after the document is left out when Override Save gives each data set its own document file. It counts again, as Save and Close does, when a step can open, activate or close a document, since the save may then be of another one.
- After `document.exportPresets.import`, an Export for Screens step with an empty `folder` writes no file and one with `zip: true` writes only into its folder itself, so the error log may be at the other places.
- In a recorded batch, a Blob Brush step with Merge Only with Selection links to the stroke when `select.remove` or `select.toggle` left only the stroke selected. When `select.remove` opens a group around the stroke, the objects left in the selection are followed.

Tests: `crates/engine/src/cmd/fileio/action_batch.rs`, `crates/engine-tests-files/src/cmd/fileio/action_batch.rs` and `crates/engine-tests-draw/src/tests/shapetools.rs`.
