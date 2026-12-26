- SVG import reads the raster files that the `<feImage>` elements of a filter link
  to, by the rules for the files `<image>` elements link to, and the SVG filter
  effect holds them as data URLs. The document, its saves and an SVG export show
  the picture without the file. A filter holds at most 64 KB, its images
  included; one whose files don't fit or can't be read is left out with a
  warning, as before.
