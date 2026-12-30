When `kshow` reaches the end of a string, EPS import puts art from its procedure after the glyphs, even when the glyphs stay separate. If an error stops the string, objects stay in the order they were drawn. When several Type 3 glyphs or Type 42 outlines form a group, the art stays outside it, as it does for composite fonts. A stroke in the procedure no longer joins a fill drawn before the string. A stroke after the string no longer joins a fill drawn by the procedure.

Tests: `crates/eps-read/src/import/tests_type42.rs` and `tests_generators.rs`. Headline numbers unchanged.
