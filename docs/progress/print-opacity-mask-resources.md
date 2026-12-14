Print separations preserve the source pixels in opacity masks that use images, placed documents, symbols, patterns, or vector brushes when the same resources also appear as artwork.
Placed masks use the linked file's brushes and evaluate scatter in the linked file's coordinates in the preview and exported PDF.
Mask links share the reads retained for ordinary placements. Print preview and PDF output separate brush colors after evaluating the stroke, including gradients and changes made on symbol instances. Linked brush artwork can use placed documents of its own. Live artwork inside a placement shares the PDF generation budget.
Temporary definitions can use vacant IDs when the next ID reaches the ceiling.
