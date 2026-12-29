- SVG import knows the opened SVG by its path when a `<use>` links to a file
  (<https://www.w3.org/TR/SVG2/struct.html#UseElement>). A file beside it with the
  same text is a file of its own and shows its art. SVG text without a path is
  still known by its text and folder. Tests: the `own_file` and `same_text` ones in
  `crates/svg/tests/it/import_linked_uses.rs`.
