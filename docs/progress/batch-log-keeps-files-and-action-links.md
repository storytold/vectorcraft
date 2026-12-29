Batch keeps more existing files from its error log, and Action Studio links batches to a stroke more exactly.

- `action.batch` refuses an `errorLogPath` that is an existing file an Export for Screens step can write with a preset that a step of the batch saves or imports. It also refuses an image beside a DXF or DWG drawing the step can write, and a file that a save or an export to a path can write beside its own file, such as an artboard file or a linked image. The check runs before the log is made, so the file stays as it is.
- In a recorded batch, a step after `select.remove` or `select.toggle` took the stroke out of the selection no longer links the batch to the stroke. Neither does a Blob Brush step with Merge Only with Selection after a step picked the stroke together with other objects.
- `docs/mcp.md` says when a `+` art mark takes in objects of unmarked steps, and that a ligature inserted with `text.editRange` needs all its features and a check of the glyph drawn.

Tests: `crates/engine/src/cmd/fileio/action_batch.rs` and `crates/engine-tests-draw/src/tests/shapetools.rs`.
