# Selected swatches in scripts

`app.activeDocument.swatches.getSelected()` gives a script the swatches selected in the Swatches panel, those of a selected color group included, in the panel's order. A script run without a window gets an empty array. A swatch selected in the panel also stays selected when Swatch Options, Undo, Redo or a script renames it, and Undo of a deletion does not select the swatch again.
