# Work started while the installed fonts are read for the first time

In the desktop app, a plug-in filter that runs in the background waits until the type of its document is laid out in the
installed fonts. The progress window shows `Loading fonts…` meanwhile. The filter is then given the objects it was started
on as they are laid out, and its output applies. An edit, another selection or Cancel ends the wait. When the document has
no type, no placed documents that can hold type, and no font names still to look up, the filter starts at once and the
document keeps its revision when fonts change.

In the browser, a filter starts at once on the objects it was started on, as the current fonts lay them out.

The events of script palettes wait in line until the fonts are read when an open document has type, so their handlers read
the final bounds of that type.

Type that is laid out again is no longer taken for an edit in these places:

- A file picked in Font Studio and a folder picked for a paired PDF export are used.
- Auto Space and Kern saves the kerning it made.
- Picking the color of a freeform gradient's point, or the color that Image Trace ignores, goes on.
- Retype keeps its result and its scan mode when the type lies beside the selected objects.
- A Replace that fails selects the earlier objects again.
