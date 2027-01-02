# Exports, linked files and open requests

## Color adjustments of linked images

Effect › Color Adjustments now recolor linked images as they do embedded ones, on the canvas and in exports. While the effect is live the document keeps the link and the file is not changed. The copy that an export or Expand Appearance writes of a recolored image is made from the file's pixels and embedded, without a link; images the adjustment doesn't change keep theirs, and their color mask. Before, a linked image kept its colors under every adjustment. What a color mask hides stays hidden, and the missing-file placeholder keeps its colors. When only the preview of a linked image is loaded and its file can't be read, the canvas and the pixel formats show the preview recolored, while SVG, PDF, EPS, print and Flatten Transparency write it in its own colors, with a warning when the image is written (in print and PDF, when it is on what prints). Expand Appearance and Expand leave the object that adjusts such an image with everything in it, expand the others and name the file. That includes type with an inline graphic whose symbol shows such an image. A file saved while a pattern is edited keeps all the pixels of a linked image that only the pattern's original art shows, also with Include Linked Files off. Recoloring an image with spot channels drops them, now with a warning. An object with more than 1,024 adjusted images draws all of them. Edit Colors still leaves linked images alone. Tests: `crates/engine-tests-files/src/tests/linkadjust.rs`.

## Files in the original of an edited pattern

A file saved while a pattern is being edited also holds the pattern as it was before, which Cancel puts back. The linked files and images in that art are treated as those in the layers are. A save in another folder keeps the links to them, an image that only that art embeds keeps its full resolution, and a file for an older version holds the art of its placed documents. When the file of a placed document is missing, the older version holds its preview instead, and the save warns of it.

## Artboard files and open documents

A save of a VectorCraft document or template with Save each artboard to a separate file updates the open documents that place the file of one of the artboards, as it already did for those that place the document itself. Each document gets one Update Links step, also when it places several of the files. Before, such a placement kept the old version until Update Links.

## Open requests while a file is read

A request to open a file that is still being read to open is no longer dropped in two cases. When another program has replaced the file since, it is read again and opens once, as it is now; if the new version can't be opened, also after the answer to its color profile question, the error says so and the version from before opens. A request with parameters for an importer opens a document of its own beside the one being read, as it does once that one is open. When the file is read for a closed document that is being reopened, that request leaves it its tab place, also when the request asks a question first.

## CSS, cut and 3D exports

A CSS export, a cutter program and the 3D assets no longer replace a version of the document's file that another program has written. They compare the file before they write, as the other exports do, and leave that version where it is. This holds for `css.export`, `cut.export` and `assets.export3D` in the window, headless and in a batch, for the CSS Properties panel with the pictures beside a CSS file, and for the 3D assets of the Asset Export panel and Export for Screens. Commands, scripts and agents get `CHANGED_ON_DISK`, and a person who starts the export in the window is asked before it replaces that version. To keep both versions, export under another name.

## Size check of Export for Screens

Export for Screens and Asset Export check the size of every raster file before they make the folder or write a file. A row whose file is larger than its format or the computer's memory allows stops the export with no files left behind, in every raster format. Before, the files of the rows above it were written first, except where a side of a JPEG XL file was too small. An export into a ZIP makes the folder once the archive is ready, so one that fails or is canceled before then leaves no folder.
