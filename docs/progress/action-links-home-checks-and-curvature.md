Fixes to recorded actions, Home's recent files and the Curvature tool, with docs that say what the commands do.

- Under read roots, Home no longer looks up recent files while it draws. A background check finds out whether the request may read a file, and the file icon shows until then. A new version of the file is checked again, and a refused request takes no preview away from the user. This corrects how `panels-preferences-exports-batches.md` left out these previews.
- Action Studio links a batch to the last stroke after a step recalls a saved selection that holds it, and after a restored selection was skipped because its objects are gone. The skipped step is left out of the recorded batch.
- Replay is dimmed with nothing selected for `object.transform`, `object.setProps`, `object.setOverprint`, `object.distort`, `object.puppetWarp` and `object.tag.removeAll` recorded without `ids`. A selected guide is enough for `object.transform`.
- Recording adds no art mark that playback would refuse: at most 128 for a step with those of its batch, and 64 for a batch. Later steps then keep the recorded ids.
- A batch checks the steps of an `action.batch` inside it before its first step runs, so a wrong value leaves no saved file behind.
- The Curvature tool keeps its current point after a quarter turn with an uneven scale, and goes on with the two points that Undo left after a scale.

Tests: `crates/engine-tests-draw/src/tests/action_art.rs`, `crates/engine-tests-draw/src/tests/curvature_undo.rs`, `crates/engine-tests-draw/src/tests/shapetools.rs`, `crates/engine-tests-paint/src/tests/effectedit.rs`, `crates/engine/src/tests/actionstudio.rs`, `crates/ui-egui/src/canvas/home/recent_previews/tests.rs`.
