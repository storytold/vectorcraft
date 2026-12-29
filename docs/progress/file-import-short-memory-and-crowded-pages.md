Files that are read when memory is short. A `.doc` file whose section properties go past 16 MiB opens without them, with the warnings for headers, footers and note numbers that can't be read. A `.doc` file with an unusual size limit for its short streams is read whole, and one over 64 MiB is refused with the memory error before it is read. A DXF or DWG drawing that keeps only the start of a large external reference still fails when the file of that reference changed. The objects of one part count exactly when an object's text is what finds the memory short.

A drawing placed from disk is read again through the file that is already open, so that can't fail because the system has no file handle left.

`.ai` import keeps the shadow of an image live when the copies of a Transform turn it by 90 degrees and each axis stays within 10,000 pt. Outlined type in a group or layer is matched with the page's type also when a Transform moves the group's own fill. A font the file carries isn't kept for type set letter by letter when it has a letter only as part of a ligature.

The PSD and PSB rules for `document.open` and `file.place` (`psd-read-in-parts.md`) are those of the built-in reader. An `importer` whose manifest sets `readsParts` reads the parts it needs of a file it opens, unless `linkPages: true` is set, and of a file over 64 MB that it places. Any other importer gets the whole file, up to 128 MiB.

Retype reads the first rows that fit of a page with a frame and more than 4,096 letters. Headline numbers unchanged.
