# File names keep the marks of their letters, and saves leave no files where deleting is denied

- A file named after an artboard, an asset, a slice, a library or a recovered document keeps the
  combining marks of its letters, and a zero-width joiner or non-joiner between two letters. So does a
  packaged font that is named after its family and style. Characters that no file name takes are still
  replaced, or left out of a font's name. The name of an artboard, an asset, a slice, a library or such a
  font is cut after 200 bytes in the file's name. In Export for Screens, in a package, in an export of 3D
  assets and in the destination folder of a batch, the second of two names that differ only in a
  composed and a decomposed accent gets a number, as for two that differ only in case.
- A WebP file that ends in its picture, or in the first frame of an animation, opens with the warning
  that a part of its picture may be missing, when enough of it is there to open it.
- A save, a copy or an export to a path that ends in a slash, or that is a folder, is refused, and the
  error names the path. `vectorcraft-cli` refuses such a path too, also for `thumbnail`.
- On Windows, a save first tries whether a new file in the folder can be deleted again. Where it can't,
  the temporary file is in the system's temporary folder, and the content is copied into the document. When
  the copy into a new file fails and the incomplete file can't be deleted, the error says where it is.
- A save that makes its `.tmp` file beside the document makes the `.unfinished` file that marks it
  first. On Windows, the second name of a document that a save uses before it writes any content has
  such a mark as well. The cleanup of files that ended processes left also removes the marked
  `.tmp~RF….TMP` names, under the same conditions as for marked `.tmp` files, and the marks that have no
  file. A file without a mark stays, because it can be the only copy of its content.
- An edit that would put symbols inside each other deeper than 128 levels is refused with that limit in
  the error.
