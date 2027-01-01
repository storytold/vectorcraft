# Linked EPS files and image variables

A linked image whose file is an ordinary EPS file now shows the file's art. It becomes a placed document in the same box when the document opens or its link is updated, in the layers and in symbols, masks and patterns. Before, it stayed on its low-resolution preview and was listed as missing while the file was there. A DCS file is still read as an image. An image with a color mask or one changed by Perspective Distort or Free Distort stays an image.

An image variable can now bind a placed document. An EPS file or PDF page that a `.ai` binds to an image variable opens as a placed document that stays bound and keeps the copy of the file that the `.ai` includes. Choosing a data set shows an image file as a linked image and an EPS, PDF, `.ai` or VectorCraft file as a placed document, in the bounds of the bound object. The data set skips document files for images with a color mask or images changed by Perspective Distort or Free Distort, and warns when a document file cannot be read or shown. Saving a `.ai` writes a placed document as art, so the binding is left out there with the existing note.

Tests: `crates/engine-tests-files/src/tests/links.rs`, `crates/engine-tests-files/src/tests/dcs.rs`, `crates/eps-read/src/import/tests_native.rs`.
