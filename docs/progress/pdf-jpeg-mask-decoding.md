PDF import reuses retained JPEG data across placements. Gray and RGB JPEGs are decoded in pattern cells, soft masks, and Type 3 glyph artwork. They are also decoded on pages with image transfer functions or when a resource default replaces their device color space. Images rejected by the decoder are skipped (#11368).

Pages that set transfer functions also decode these JPEGs after 4096 nested graphics-state saves or after saving dash or clipping settings.

Masked and unmasked DeviceGray and DeviceRGB JPEGs retain embedded profiles. By default, export keeps valid profiles supported by the PDF compatibility setting. Export removes them and their JPEG segments with Don't Include Profiles, and leaves the color space untagged in PDF/X-1a while preserving JPEG segments for images embedded without conversion.
