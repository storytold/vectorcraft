The stored brushes of a document that this version can't read, such as a brush of a type that a later version adds, stay in the document at their places when a command changes the brushes. The other brushes keep the fields that this version can't read, at every depth of their art. Before, New Brush, Duplicate, Move, Delete, Brush Options and Replace Brush Art wrote the library back without them, and so did a change of the document's color mode and of a character or paragraph style that type in brush art uses.

- The name of a brush that can't be read is taken. A brush that is made, duplicated, pasted, placed with a file or added from a library gets the next free number, and `brush.options` refuses the name as `newName`.
- The role table of the fold line tools keeps the roles that this version doesn't have and the entries that it can't read.
- A renamed symbol takes its size, its Symbol Options and the record of its variants along as they are stored.

Tests: `crates/brush/src/tests/stored_entries.rs`, `crates/engine-tests-paint/src/tests/stored_entries.rs`, `a_role_that_this_version_does_not_have_keeps_its_swatch`, `a_renamed_symbol_takes_its_stored_settings_along`.
