A `.ai` file opened from its editing data keeps the color profile that data holds for the document's color mode, RGB or CMYK. The document is tagged with the profile, its colors show through it, Edit › Color Settings' open policies apply to it, and a save embeds it. Before, the document opened without a profile unless the file's PDF part had a CMYK one.

A profile that is damaged, larger than 16 MB, shorter or longer than the size the file gives, or made for the other color mode is left out with a warning, and the art opens as before. When the editing data holds a CMYK profile, the document takes it instead of the PDF part's. Any file of the sRGB profile gives the document the built-in sRGB profile.

RGB images in the editing data still open without a profile, so their pixels are read as sRGB.
