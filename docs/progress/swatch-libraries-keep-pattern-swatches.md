# Saved swatch libraries keep their pattern swatches

Save Swatch Library… writes pattern swatches to a `.vcswatches` file, in User Defined and as a file, with their patterns and the nested patterns, symbols, images and colors the tiles use. Copy to User Defined keeps the pattern swatches of a document, and its graph designs. Adding a pattern swatch from such a library brings its pattern.

The file lists the pattern swatches under `patterns`, each with its place, and holds the document with their patterns under `document`. Earlier versions of VectorCraft open the file without these two. GPL, ASE and CSS files hold no patterns: `swatch.library.save` names the pattern swatches it leaves out in `warnings`, and the status bar shows that.

In the Libraries panel, the status bar names the item that art dropped from the canvas became and the heading it is under, and says when the search hides it.

Tests cover a pattern with a nested pattern, a symbol, an image and a global color through a file, the user library folder and Copy to User Defined, a file without the pattern part, damaged pattern parts, and the warnings of the other formats.
