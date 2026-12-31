# Export Selection as Multiple Assets

File › Export Selection as Multiple Assets… (`file.exportSelectionMultiple`), VectorCraft's own command, collects each selected object as an asset of its own and opens Export for Screens on its Assets tab with those assets checked. The canvas context menu lists it too, under Export Selection…. An object inside another selected object is part of that object's asset, and a selected path of a compound path stands for the whole compound path. The assets are one undo step. The command is dimmed with nothing selected and takes no parameters. It has a row in Keyboard Shortcuts, with no default shortcut, and an icon on custom toolbars.

It replaces the row Export Selection: One Asset Per Object in Preferences › File Handling. The preference `exportSelectionPerObject` is still stored and read: with it on, File › Export Selection… and `file.exportSelection` without `multiple` make one asset per object, as before. `prefs.set` changes it, and `prefs.list` names the menu command in `control`.

Tests: `crates/ui-egui/src/dialogs/tests_screen_assets.rs`, `crates/ui-egui/src/menus/tests.rs`, `crates/ui-egui/src/shortcuts/tests.rs` and `crates/ui-egui/src/palette.rs`.
