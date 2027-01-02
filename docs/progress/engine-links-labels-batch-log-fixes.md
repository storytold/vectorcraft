Commands for links, graph labels, layers, batches and legacy .ai files handle more cases, and warn only of what is there.

- `action.batch` refuses an `errorLogPath` that is an existing artboard file beside a source file or an open document's file when a `document.save` step without a `path`, or Save and Close, saves over that file.
- Action Studio records an update of changed links as Update Changed Links, and a previewed batch records each filter origin for the art its step ran on.
- `ui.action.stop` is refused while the file of a recorded command is read. `paint.sampleColor` refuses `meshPoints` together with `stop`.
- Release to Layers refuses a group that type wraps around as one box. Delete Symbol gives each member of nested art the wrap options it supports.
- Expand Appearance recolors members of a beveled group that have a color adjustment.
- A gradient placed on graph labels follows its style while it has the style's aspect ratio and focal point. A round one placed on a label is the labels' own.
- Legacy .ai export counts the type in the opacity masks of images, and warns of an incomplete effect only for the objects in the file.
- A text frame that takes the story of its thread keeps its saved font references when one of the fonts can't measure the text.
- The screen reader text says when an object's bounds are approximate.

Tests: `crates/engine/src/cmd/fileio/action_batch.rs`, `crates/engine/src/cmd/fileio/tests_aiimport.rs`, `crates/engine/src/tests/actionstudio.rs`, `crates/engine-tests-draw/src/cmd/graph/tests.rs`, `crates/engine-tests-files/src/tests/linkwatch.rs`, `crates/engine-tests-files/src/tests/printadvanced.rs`, `crates/engine-tests-paint/src/tests/objexpand.rs` and `crates/ui-egui/src/canvas/tests.rs`.
