# Opening a converted file that is already open

Opening a file that Save does not write back to (a FreeHand or CorelDRAW drawing, a PNG, a `.ai` without its VectorCraft document) brings the document converted from it to the front with its unsaved edits, in the app and through `open_file`, `app.open` and `file.open`, instead of converting it a second time. The document counts until it is saved under a name; the file then opens as a new document. A document restored by Data Recovery counts too.

The file opens as a new document when it changed on disk since it was read, when the open document was opened with import options (some pages of a PDF, the layers of a PSD file, a DXF layout, a text file's encoding), and when it is asked for with an importer's `params`. Templates, New from Template and fonts imported for editing give a new document each time, and `document.open` always reads the file.
