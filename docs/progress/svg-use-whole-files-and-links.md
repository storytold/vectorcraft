- SVG import: a `<use>` whose link has no fragment (`icon.svg`) shows the whole file
  (<https://www.w3.org/TR/SVG2/struct.html#UseElement>). When the art of other files is
  past an import limit, the linked elements that fit come in, and a file past a limit by
  itself no longer keeps the files after it from being read. The links (`<a href>`) in
  art that a `<use>` shows come in with each copy. Tests:
  `a_link_without_a_fragment_shows_the_whole_file` and those after it in
  `crates/svg/tests/it/import_linked_uses.rs`, and
  `links_in_art_that_a_use_shows_are_kept` and those after it in
  `crates/svg/tests/it/links.rs`.
