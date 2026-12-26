# Exported images of a gradient between two spot inks show the overprint

Some exports write a gradient as an image: a contour gradient in SVG, PDF and EPS files, a dithered fill in SVG and PDF files, and most gradients in EMF files. Between two neighboring spot inks of a Classic gradient, those images now show the two inks printed over each other, as the canvas does. Before, they mixed the two display colors evenly.

Not yet: gradients that SVG and CSS exports write as vector art, Expand, transparency flattening, and mesh points with different spot inks mix the display colors evenly.

Tests cover a dithered and a contour fill in SVG and PDF files, a contour fill in an EPS file, and a linear fill in a metafile, each also with a process color at one end.
