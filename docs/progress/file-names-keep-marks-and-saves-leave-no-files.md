# File names keep the marks of their letters, and saves leave no files where deleting is denied

- A file named after an artboard, an asset, a slice, a library, a recovered document or a packaged font
  keeps the combining marks of its letters, and a zero-width joiner or non-joiner between two letters.
  Characters that no file name takes still become `-`. Two names that differ only in a composed and a
  decomposed accent get a number, as two that differ only in case do.
- A WebP file that ends in its picture, or in the first frame of an animation, opens with the warning
  that a part of its picture may be missing.
- A save, a copy or an export to a path that ends in a slash, or that is a folder, is refused, and the
  error names the path. `vectorcraft-cli` refuses such a path too, also for `thumbnail`.
- On Windows, a save first tries whether a new file in the folder can be deleted again. Where it can't,
  the temporary file is in the system's temporary folder, and the content is copied into the document.
- A save makes the `.unfinished` file before the `.tmp` file that it marks. On Windows, the second name
  of a document that a save uses before it writes any content has such a mark as well. The first save of
  a document in a session also removes the marked `.tmp~RF….TMP` names of ended processes, and the marks
  that have no file. A `.tmp` file without a mark can be the only copy of its content and stays.
- An edit that would put symbols inside each other deeper than 128 levels is refused with that limit in
  the error.
