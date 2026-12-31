# Envelopes around symbols in `.ai` files

- An envelope around symbol instances in a `.ai` file opens live, with the instances in it, when its drawn art is the art of the symbols bent from the box of that art or from the 20 pt square that a document measures an instance by. Before, it opened as plain art. Symbols with 9-slice guides and symbols inside other symbols count too.
- The envelope still opens as its drawn art when one of its symbols holds type, when a live object or a geometry effect in its contents repeats or reshapes an instance, when the instances draw more than 10,000 objects, when symbols are nested more than 32 deep, when a symbol with 9-slice guides is in a Large Canvas file, when type lies beside the instance in the envelope, and when the envelope is in the definition of a symbol or a pattern. An object of a symbol with 9-slice guides counts as 28, the most pieces it can be drawn in. The limit of 10,000 is VectorCraft's own.

Tests: `crates/eps-read/src/import/ai/tests.rs`, `crates/eps-read/src/import/ai/envelope_symbols.rs` and `crates/eps-read/src/import/native/build.rs`.
