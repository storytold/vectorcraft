Print separations preserve the source pixels in opacity masks that use images, placed documents, symbols, patterns, or vector brushes when the same resources also appear as artwork.
Placed masks use the linked file's brushes and evaluate scatter in the linked file's coordinates in the preview and exported PDF.
Mask links share the reads retained for ordinary placements. Print preview and PDF output separate brush colors after evaluating the stroke, including gradients and changes made on symbol instances. Linked brush artwork can use placed documents of its own. Live artwork inside a placement shares the PDF generation budget.
Mounted brush masks keep their source images. Inline symbols in mounted masks keep their natural sizes.
Scatter symbols apply white knockout to each paint on PDF separations. PostScript separations convert generated brush artwork to the selected ink.
Temporary definitions can use vacant IDs when the next ID reaches the ceiling.
