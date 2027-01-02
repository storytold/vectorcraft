# Saves pass over temporary files that an ended process left

- A save takes the next free temporary name when an ended process left files at the names that its own
  process ID and counter give. It then replaces the document with one rename. The files that were left
  stay. This also covers new files, the file in the system's temporary folder and the copy of the old
  content that a save keeps while it overwrites a document in place.
- A save on Windows leaves no second name of a document beside it when the access control lists of the
  document and its folder deny deleting.
