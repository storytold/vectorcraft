# Windows saves keep permissions and refuse changed names

- A save on Windows keeps the access control list, attributes, creation time and named streams of the
  file it replaces. A file that denies writing is not replaced. When a save stops while it replaces the
  file, or cannot copy the file aside before it overwrites it, the error names the file that has the new
  content. When the file cannot be opened for writing, the save removes the new content and the error
  names no file. `vectorcraft-cli thumbnail` replaces its output in the same way. When it fails, it
  removes its temporary file, unless the error names the file that has the new content.
- A save or export to a name that Windows would change (a colon, a dot or space at the end, a folder
  name with a dot at its end, a device name) is refused with the reason.
- A save to a file that another program holds open reports the system's error for that and not
  `READ_ONLY_LOCATION`.
- An open that fails because the file is missing or cannot be read names up to four copies that a save
  cut short left of a file with that name and that the app may read. The name can differ in case where
  the file system ignores case. The copies of a file whose name is longer than 180 bytes start with the
  first part of that name and have letters that tell it from other names. The ones that earlier versions
  left for such a file do not say which file they are of, so they are not named. An open that was
  canceled, and an error with a code of its own, names none.
- The first save of a document in a session removes the unfinished `.tmp` files of ended processes of
  the same computer beside it, once they are an hour older than the document. Only a `.tmp` file with an
  `.unfinished` file beside it that names the same save counts as unfinished: a save makes that file while
  it writes the content, and removes it before the content is put in place or an error can name it.
  Another file that got the name of a moved `.unfinished` file marks nothing. A `.tmp` file that a save
  error named also has an empty `.keep` file beside it, or in the system's temporary folder, and stays.
- `vectorcraft-cli.exe` and `vectorcraft_thumbnail_handler.dll` have a version resource.
