The Advanced Search & Replace panel finds and changes objects and text by one to five conditions. `and` binds tighter than
`or`, and removing a condition between an `and` and an `or` keeps the `or`. The structured forms of `edit.search`,
`edit.searchSelect` and `edit.findReplace` take the same queries. An unknown key at any level of a query or a replacement is
an error. New art takes the paints of the matches that `edit.searchSelect` selects, as after `select.set`. From Selection
gives no fill or stroke condition for a group, an image or other art that such conditions never match.

In a group of conditions joined with `and`, the style conditions on text must hold on one run, and a text match counts only
when every run it touches meets them. A replacement changes the runs and the text that the conditions match, and the whole
text of an object that other conditions match. Paragraph breaks that a replacement puts in give the paragraphs the same
attributes wherever the runs of the text end. Text that replaces an inline graphic is plain text. Empty runs count only in
empty text, also for a negated condition. An empty regular expression matches nothing. Any other one that can match an
empty string or compiles to more than 2 MiB is an error. All regular expressions of one search share 2 seconds, and a search
that needs more is an error.

The Selection scope is the selection that was made outside the panel last. Find Next and Select All select in it without
changing it. Stroke weights are typed in the Stroke unit, font sizes in the Type unit and path lengths in the document's
units.

Shape replacement skips clipping paths, graph-owned art, groups with protected descendants, and targets inside or above the
template, and it skips descendant matches after replacing an ancestor. It counts copied objects against a hard cap and
measures symbol instances by their art. A copy that replaces a horizontal or vertical line is as long as the line. Copies
keep their internal connector, trace, clipping, mask, blend and fitted-type references, and a copied symbol set keeps its
Symbol Set Density. A captured shape is dropped when another document becomes active, at File > Revert, after Undo
and Redo, and when the shape is deleted. A canceled drag keeps it.

The panel replaces the Advanced Find & Replace Art panel. A saved workspace that has the old panel opens without it.
`art.find`, `art.replace` and `art.used` stay as commands. `art.find` and `art.replace` search by caps, joins, overprint,
blend mode, graphic style, note, tint, swatch link and gradient color, which the panel does not. `art.find` can also add the
matches to the selection or remove them from it, `art.replace` changes the matches, and `art.used` lists the colors, fonts,
styles, symbols, images and names that the art uses.
