# EPS import: Symbol and Zapf Dingbats read by their own encodings

Type in the Symbol font that an EPS only names opened as Latin letters: `(abg) show` came in as "abg" instead of αβγ, and infinity was a yen sign (#14499). The import read every such font's codes as Latin text.

A font named Symbol or ITC Zapf Dingbats now has its built-in encoding, so its codes read as the Greek letters, math signs and ornaments they stand for. Codes of a copy that the file gives other glyph names read by those names. The pieces of tall brackets take the characters Unicode has for them.

Where the installed Symbol font doesn't know the Greek characters, as Windows' own, another font draws them.

Some old dingbats fonts have their ornaments at the codes of Latin letters. When one is installed as the font, its type keeps the codes, as before, because it has no glyph for the ornaments' characters.
