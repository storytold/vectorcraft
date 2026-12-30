Fixes to checks that run before a command, to export settings and to panels and dialogs.

- Action Studio links a `command.batch` to the last stroke when one of its steps runs on the stroke, not when a step only selects it. A Blob Brush, Pencil or Paintbrush stroke drawn with Keep Selected off is not selected when it plays alone or without a later entry that ran on it; it is selected when such an entry plays with it. This corrects `action-studio-select-new-art.md`. Playbacks that end before the panel is drawn are announced as one count.
- A batch checks the `textureImage` of each effect before its first step. `file.place` and `file.place.queue` in a saved action or journal play with a key they do not read.
- `assets.export` keeps a saved folder per format or item when `assets.settings.set` changes another setting.
- A one-drag Reflect outlines no art that it leaves in place.
- The load warning about Mockups that open as plain art counts those in the art of stored brushes too.
- Under read roots, the preferences leave out an export folder or folder preference written as another system's path, and Home draws no preview of a recent file outside them.
- A folder the person sets in Preferences is theirs, also after automation gave the same one.
- Saved preferences with an unreadable docking value or workspace list are kept as a copy, and the lists are reported.
- The preset managers follow a preset that was renamed before the next frame. Relink shows different folders for files whose paths use different separators. The notice about an earlier crash counts as shown only without progress beside it.

Tests: `crates/engine-tests-draw/src/tests/shapetools.rs`, `crates/engine-tests-draw/src/tests/xform.rs`, `crates/engine-tests-files/src/cmd/fileio/tests_screens.rs`, `crates/engine-tests-files/src/tests/place.rs`, `crates/engine-tests-session/src/tests/params.rs`, `crates/engine-tests-session/src/tests/prefs_roots.rs`, `crates/format/src/lib.rs`, `crates/ui-egui/src/canvas/home/recent_previews/tests.rs`, `crates/ui-egui/src/chrome/status_bar.rs`, `crates/ui-egui/src/dialogs/flattener_presets/tests.rs`, `crates/ui-egui/src/dialogs/relink.rs`, `crates/ui-egui/src/layout_migration/tests.rs`, `crates/ui-egui/src/panels/action_studio.rs`, `crates/ui-egui/src/prefs_dialog/tests.rs`.
