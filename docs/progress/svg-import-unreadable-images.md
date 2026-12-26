- SVG import warns once for each reason an image is left out: a damaged data URL
  or one of a type VectorCraft doesn't read, an SVG image that isn't well-formed
  or has no usable size, and a file linked from an embedded SVG image. A linked
  raster file without a readable size keeps its place as a placeholder. An image
  whose pixels can't be read is kept, with a warning. A raster image with
  `visibility="hidden"` gives that warning too, and isn't imported. A TIFF with
  more pixels than may be decoded is called too large, not damaged.
