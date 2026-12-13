# Canonical font names in text commands

`text.create`, `text.createInPath`, `text.setStyle`, and `text.setRangeStyle` store the canonical names of known fonts supplied through the command. A family alias keeps the requested style when available, and a full face or PostScript name identifies its face. Unknown names stay as supplied for missing-font reporting.

An AI file's editing data can use the PostScript font name for text created or styled through these commands, including text specified by an alternate family name.
