- SVG import reads no files for art of another SVG file that `display:none` hides, so
  hidden links don't use up how many files may be read. A filter named by `url (#id)`
  in such a file is kept, and the paint of a hidden span no longer counts as art left
  out. Tests: `undisplayed_linked_art_reads_no_files` and
  `a_filter_named_with_a_space_is_copied` in `crates/svg/tests/it/import_linked_uses.rs`,
  `an_undisplayed_span_takes_a_paint_only_for_what_is_shown_in_it` in
  `crates/svg/src/import/circles/outside.rs`.
