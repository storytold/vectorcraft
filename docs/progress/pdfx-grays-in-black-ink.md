# PDF/X-3 and PDF/X-4: grays print with black ink only

A color set in the Gray model is written as black ink in PDF/X-3 and PDF/X-4 files (#15091). Before, it was tagged with a gray profile, and a RIP that converts it to CMYK gave it cyan, magenta and yellow too, so black text in Gray became four-color text.

- It applies where the file writes CMYK colors as plain CMYK: with a CMYK output intent that is the document's own profile (the default), or with `profiles` set to `none`. Otherwise grays stay tagged, as CMYK colors do.
- Fills, strokes, type, gradients, meshes, patterns and symbols follow it. In a CMYK document, a gradient between a gray and a CMYK color keeps its gray in black ink, except a Contour gradient and one with Dither. Those are still written as RGB images, as before, unless one with Dither overprints. In an RGB document, one between a gray and another color is still written in RGB, unless colors are converted to a CMYK destination.
- Not covered: in an RGB document whose colors are not converted to a CMYK destination, transparency groups (such as art with an opacity, a blending mode or an opacity mask of its own that is drawn as one) blend in RGB, so a gray in one can still print in four inks.
- A gray image without a profile of its own is written in DeviceGray, which prints on the black plate too. So is a gradient between grays that is drawn as an image, as a Perceptual one or one with Dither is. One that carries a gray profile keeps it, as a CMYK image with another profile does. Images and gradients of RGB colors stay RGB, also where every pixel is gray, unless a CMYK destination converts them.
- With Discard White Overprint on, a 0% gray in the art of a brush on an overprinting stroke knocks out, as in printed separations: it is written as [0% of every plate](white-in-overprinting-brush-art.md).
- Grays and gray images in an opacity mask stay as they were: they mask by their brightness. So do images of RGB colors there whose pixels are all gray, and gradients drawn as such an image, also when colors are converted to a CMYK destination.

Other files don't change: the default PDF, PDF/X-1a, PDF/A and files with `profiles` set to `all` are written as before. A PDF/X file opened without its editing data now gives these colors as CMYK, not Gray.
