Edit › Keyboard Shortcuts has two tabs for on/off settings with no default shortcuts. A Preferences row turns a
preference on or off and saves it. Its ID in `shortcuts.set` and `shortcuts.list` is `ui.preferences.toggle {"key":"usePreciseCursors"}`.
A While Held row inverts a view setting (`ui.whileHeld {"command":"view.smartGuides"}`) or a preference
(`ui.whileHeld {"preference":"selectInsideUnfilledShapes"}`) from key press to release, including during a drag.
The setting goes back when the window loses the keyboard, a dialog opens or, for Outline, another view becomes active.
The temporary change is omitted from saved settings, undo history and action recordings. A change made another way
while the key is down stays. A letter types its character while the Type tool edits text.
Tests include `shortcuts::switches::tests` and `shortcut_editor::tests::a_setting_has_a_row_on_the_tab_of_its_kind`.
Headline numbers unchanged.
