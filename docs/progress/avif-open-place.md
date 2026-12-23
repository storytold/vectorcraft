# AVIF images open and place

AVIF images open and place from `.avif`, linked or embedded, as the [supported file formats](https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/supported-file-formats-in-illustrator.html) page lists AV1 Image for Open and Place. AV1-coded single pictures and grids at 8 to 12 bits are read, with an alpha image, and the container's crop, rotation and mirror are applied. craft-image-codecs decodes them in the engine's default `avif` feature.

VectorCraft's own rules:

- An RGB ICC profile is converted to sRGB with the relative colorimetric intent, or with its perceptual table when it has none for that intent. A grid without color information takes its first tile's profile. Without a profile that converts, the `nclx` box's BT.709, linear or sRGB curve and its Display P3 or BT.2020 primaries are converted.
- PQ and HLG images are clipped at SDR reference white, and their ICC profile is not applied.
- EXIF resolution tags from 1 to 100,000 ppi size the image. Other images take 72 ppi.
- An image sequence opens as its primary still image.
- A material map can't be an AVIF file and is refused with a message.
- SVG import leaves a linked AVIF file as a placeholder with a warning. File › Open and File › Place then read it with the SVG's other links.

Layered images, sequences without a still image, and files in which an item refers to the primary image in more than one `auxl` box, which ISO/IEC 14496-12 does not allow, are refused with a message. The web build and builds without the feature do not list `.avif`, leave the files to an installed importer plug-in that reads them, and otherwise refuse them with a message. The image size is checked before allocating, and the tiles that a grid lists, the alpha grid's included, are counted against the same pixel allowance before they are decoded (`crates/engine/src/cmd/fileio/tests_avifread.rs`).
