# Gradients in fills larger than the page in EPS and PDF files

A contour gradient's image in PDF and EPS is at most 1,024 samples a side, and fewer for an outline with many edges. Where that would make it coarser than the document's raster effects resolution, it covers only what the page shows, bleed included, with one sample around it. Each sample still measures its distance to the whole outline. An image within the limits covers the whole contour.

Where the image of the page does not fit the clip of a PDF 1.3 file or the size limit of an EPS page, the export writes the coarser image of the whole contour, and the first color stop when that does not fit either. PDF 1.3 clips an image to the samples that are at least half covered, so parts of a fill narrower than about half a sample can be missing from the coarser image.

A linear, radial or diamond gradient that repeats or reflects over an area needing more than 256 runs or 16,384 stops has its stops repeated over what the page shows. Where two spot inks are written in process colors, the stops added between them count toward that limit.

An SVG file has no clip at the artboard, and a viewer can show art outside it, so the images in an SVG cover the whole fill. EMF, WMF and PICT images of gradients cover what the artboard shows at any size.

Tests: `crates/color/src/gradient/spread/tests.rs`, `crates/effects/src/contour.rs`, `crates/eps/src/tests.rs`, `crates/pdf/src/tests/pdf13.rs`, `crates/pdf/src/tests/spot_gradient_images.rs` and `crates/pdf/src/tests/spread.rs`.
