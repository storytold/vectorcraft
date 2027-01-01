# Missing images of DXF and DWG drawings are found again after Save As

A DXF or DWG drawing that is opened without its linked images and saved in another folder finds the images once they are
back in the drawing's folder. This holds for a path the drawing gives from its own folder and for one that names no place
on this system, and for the linked files of a `.ai` file that names them that way. A drawing, a `.ai` file or a document
placed without Link keeps its images that are missing or cannot be read linked to their places in its own folder. A link
whose file is at its full path has only that path until the document is saved. A path that names no place on this system
stays as it is. An export reads a file that was never read once it turns up at the link's path. It can read the file at the
relative path when the link's path is neither a full one on this system nor a `file:` URL of this computer. When several links share the stored preview, all of
them must lead to the file that is read. The clipping path of a PSD file clips the exported image. The same holds for a
document made with New Document from State. In a document saved on another Windows drive, links get full paths. The link of
a missing file keeps its path when that is already a full one, or when neither stored path names a place on this system. In
a document that an earlier version saved in another folder, the images that were missing then may not be found when they
return. They can be relinked, or the drawing can be opened again and saved.
Tests: `crates/cad/src/import/tests_image.rs`, `crates/eps-read/src/import/ai/tests.rs`,
`crates/engine-tests-files/src/cmd/fileio/tests_dxfimport.rs`,
`crates/engine-tests-files/src/cmd/fileio/tests_psdread.rs`, `crates/engine-tests-files/src/tests/links.rs`,
`crates/engine/src/cmd/links.rs`, `crates/engine/src/cmd/place/document.rs`,
`crates/engine/src/tests/link_size_limit.rs`, `crates/import/src/freehand.rs`. Headline numbers unchanged.
