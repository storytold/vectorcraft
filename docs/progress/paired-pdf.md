# Print and cut PDFs (#14141)

Object › Cutting › Export Print and Cut PDFs… (`cut.exportPdfs`) writes a PDF to print and a PDF to cut from one
document revision, with the same artboards and registration marks. Objects with a cut or fold role don't show in
the print PDF; lines inside symbols and placed files are not recognized.
The command also runs without a window. On the web it is turned off, because it needs a folder to write into.
See [the command reference](../mcp.md#paired-print-and-cut-pdfs).
