- SVG import reads the raster files in the SVG's folder that the `<feImage>`
  elements of a filter link to, and the SVG filter effect holds them as data
  URLs. The document, its saves and an SVG export show the picture without the
  file. A warning names the embedded files. A filter holds images whose
  data URLs take up to 1 MB together, beside 64 KB for the rest of its code; one
  whose files are outside the folder, don't fit or can't be read is left out
  with a warning.
