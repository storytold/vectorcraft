A TIFF of 16-bit or 32-bit floating-point gray samples opens, places and draws as a 16-bit gray image and keeps the gray ICC profile it embeds. SVG export writes the image as a PNG with that profile. Floating-point RGB samples still become 8-bit.

The full-size composite and the preview of an RGB `.pcraft` document carry the RGB ICC profile that the document names, as its combined layers do, unless the PNG in the file has a color space of its own.

When a PDF or `.ai` soft mask with a transfer function has CMYK art, the grays made from its inks go through the CMYK profile that the file's pages paint with, whatever the color management policies are, or else through the working CMYK space, whatever document is in front. The same holds for a mask that becomes the opacity of gradient stops. The file is read again when the working CMYK space changes before the document opens. A file that is placed uses the settings of the document that takes it in.
