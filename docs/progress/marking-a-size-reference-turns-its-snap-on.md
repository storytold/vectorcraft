# Marking a size reference turns its snap on

**Mark Size Reference** in the Snapping menu turns on the snap to the size it marks. Before, the size was marked and resizes did not snap to it unless Snap to Size Reference was on too. **Clear Size Reference** turns the snap off when no other open document has a marked size. The menu dims it while the current document has no marked size or the snap is off. Marking a size while Allow Snapping is off shows a warning in the status bar.

Snap to Size Reference no longer has a row in the Snapping menu or in Preferences › Smart Guides. Scripts can still read and set `snapToSizeReference`. A failed command batch puts the preference back together with the marked size. Plug-ins can no longer call the two commands, because a plug-in may not change preferences: a plug-in whose manifest lists `select.markSizeReference` or `select.clearSizeReference` is refused when it is installed.
