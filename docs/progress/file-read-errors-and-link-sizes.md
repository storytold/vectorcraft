# Errors while a file is read, and the sizes of links

A file read in parts that the system can't read opens with that error. Before, a reader could take the error for damage and open a preview instead. A cancel at the last progress report cancels the read. A change to a file while VectorCraft looks for a CDR drawing in it is an error.

A DXF drawing read in batches keeps an insert whose attributes have too much text, and measures its blocks in the order of the drawing. A TIFF with a resolution of an unusual type is read whole. A PSD row count no longer decides how much is read for the row. A plug-in importer that reads in parts has to be named for a file over 128 MiB whose first 64 KiB hold only printer commands. A FreeHand name without an end stops the read early.

A link keeps the size of the bytes that were read. A placed document whose file changes during the check is listed as modified or updated. Saving with linked files no longer gives a placed document the plates of a DCS file. `object.mockup.set` takes the `strength` of `null` that `object.mockup.info` reports.

Tests: `source.rs`, `tiff_parts.rs`, `appearance/wire.rs`, `freehand/src/tests.rs`, `import/build.rs`, `import/tests_parts.rs`, `hpgl/tests.rs`, `tests_psdread.rs`, `tests_cdr.rs`, `links.rs`, `plugin_import.rs`, `dcs.rs`, `mockup.rs`.

Headline numbers unchanged.
