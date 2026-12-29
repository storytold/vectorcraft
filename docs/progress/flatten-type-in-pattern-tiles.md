# See-through type in a pattern tile is flattened

Exports to files without transparency (PDF 1.3, PDF/X-1a and PDF/X-3, EPS and legacy `.ai`) expand a pattern fill when its tile holds art with transparency. Type in a tile did not count, so a tile whose only see-through art was type stayed a pattern fill and was not flattened.

Type now counts like a shape when it has opacity, a blending mode, an opacity mask, an effect, or a fading gradient on its characters or its frame. It counts at every depth of nested patterns that the canvas draws. Empty type without a painted frame and hidden type do not count.

A legacy `.ai` file with `transparentImages` set to `flatten` (the default) expands these tiles too. It keeps its rule for transparent art other than images: the expanded type is written opaque.

Tests: `crates/engine/src/tests/legacy_ai.rs`.
