# Work started while the installed fonts are read for the first time

A plug-in filter that runs in the background waits until the type of its document is laid out in the installed fonts. The
progress window shows `Loading fonts…` meanwhile, and `ui.inspect` reports `waitsForFonts` for the run. The filter is then
given the objects it was started on as they are laid out, and its output applies. An edit, another selection and Cancel end
the wait, and the filter does not run. On a document without type it starts at once.

The events of script palettes wait in line until the fonts are read when an open document has type, so their handlers read
the final bounds of that type.

Type that is laid out again is no longer taken for an edit in these places:

- A file picked in Font Studio and a folder picked for a paired PDF export are used.
- Picking the color of a freeform gradient's point, or the color that Image Trace ignores, goes on.
- Retype keeps its result and its scan mode when the type lies beside the selected objects.
- A Replace that fails selects the earlier objects again.

A document without type keeps its revision when the fonts change.
