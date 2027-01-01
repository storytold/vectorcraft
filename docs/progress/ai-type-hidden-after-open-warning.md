# A warning when opened type no longer fits its frame

`.ai` and EPS files: opening one now gives a warning when area type no longer fits its frame, so that text the file shows at the end of the frame is hidden (#6332). That happens when a font isn't available and the fallback font's letters are wider. The warning names the text objects by id, the first 20 of them, as the warnings of Print and the exports do. Placing such a file, linked or not, and pasting its art give the warning without ids, as the objects get other ids there.

Type is checked in the fonts the document opens with: when a font beside the file (Preferences > Type > Load fonts from the document's Fonts folder) makes it fit, there is no warning.

Only text that the file's own layout sets in the frame counts: text that was already overset in the file opens without the warning, and so do type on a hidden layer and blank lines that no longer fit. A frame that the import makes taller so that its lines show keeps its own warning.

Not covered: threaded type (the import reads the file's layout for the first frame of a story only), type on a path, and the type of symbols, opacity masks and patterns. Area type in files from before version 11, which is written with the `To` and `Tx` operators, gets no warning either: only type from the text document is checked. In a file whose layout doesn't count the characters of its lines, the warning comes only when fewer lines show than in the file, so a single line that wraps here and hides its end gives none.
