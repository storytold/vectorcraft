An automated export of several artboards compares the files it writes with the document's file, not the path that names them, and does so before it writes the first one. One of these files can also be a hard link to the document's file: a file that another program puts in its place during the export stays. When a person agrees to replace a file of the export that another program changed, the export replaces it, and a version written after that answer stays. A save or a copy that writes several files compares them before the first one too.

A version that another program writes while the document opens is another one than the document's, also with the same size and modification time.

A command that writes the document's file waits for a save or an export of the same file that is still written in the background. The document in front stays in front meanwhile.
