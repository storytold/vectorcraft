In the Retype panel, a font list that could not be read again no longer leaves outdated fonts to download behind. The next read, such as the one a press on Download starts, brings the rows up to date. When the font list gives a font another file while the earlier one downloads and that download fails, the row, and the font in the Missing Fonts dialog, show the new offer without the error of the earlier file. The status bar still says that the download failed.

In the Action Studio panel, resuming a command type clears the pause of all its entries before the history limit applies, so the limit removes the oldest entries first and keeps newer ones of other types. `actionStudio.setPauseType` does the same with `sameType: true`.

Tests: `crates/ui-egui/src/panels/retype/similar/tests.rs`, `crates/ui-egui/src/dialogs/missing_fonts/download/tests.rs`, `crates/ui-egui/src/panels/action_studio.rs`, `crates/engine/src/tests/actionstudio.rs` and `crates/doc/src/action_studio.rs`.
