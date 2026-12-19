# Type selection when fonts change

When a font becomes available, is removed, or changes, a threaded story can move its characters between frames. The Type tool follows its caret and selected characters by their position in the story. The selection keeps its direction and moves into the frame that holds the same range. Select All continues to select the whole story.

If a partial range crosses frames after the change, or would enter text the Type tool cannot edit, the old selection ends and the user must select the characters again. Change Case or another subsequent text edit cannot act on unrelated characters at the old byte offsets. The status bar explains why the range could not be retained. Font refresh remains a layout update, with no text edit or Undo step of its own. If a batch fails after the fonts change, the original selection is restored with the drawing and follows the same characters when it is laid out in the fonts now available.
