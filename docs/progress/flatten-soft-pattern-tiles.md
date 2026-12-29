# Flatten Transparency keeps the fades in pattern tiles

With Anti-alias off, as in the High Resolution preset, art in a pattern tile now keeps its fade where Flatten Transparency makes an image of the pattern: a raster effect such as a blur or a Feather, an image with partly transparent pixels, and an image with an image as its opacity mask. Before, each pixel of them became fully opaque or fully clear. A pattern in the art of another pattern counts too, as many patterns deep as the canvas draws, and so does a pattern that fills a clipping path where Preserve Alpha is off and the fill goes into the image. Hidden art, and art at 0% opacity outside a knockout group, does not count except in the keys of a blend, where the steps can show it.

Tests: `crates/flatten/src/fades.rs`.
