# Print and cut PDFs (#14141)

Object › Cutting › Export Print and Cut PDFs… (`cut.exportPdfs`) writes a PDF to print and a PDF to cut from one
document revision, with the same artboards and registration marks. Objects whose top stroke has a cut or fold role
and draws don't show in the print PDF. When that stroke is hidden, or has no width or opacity, the object prints as
artwork. Lines inside symbols and placed files are not recognized. A layer has something on an artboard when its art,
strokes included, reaches the artboard inside the clipping paths around it; a group's or layer's own fill or stroke
counts as artwork.
The command also runs without a window. On the web it is turned off, because it needs a folder to write into.
See [the command reference](../mcp.md#paired-print-and-cut-pdfs).
