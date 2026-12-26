# Painted live effects take every gradient setting

A live-effect plug-in with `paintOutput` may return a gradient with `spread`,
`repeats` or `contour`, and a conic gradient with a negative `aspect`. It can
return the gradients of the object it was given unchanged. Before, each of these
refused the whole result.

An unknown spread, a `repeats` that is not a whole number from 1 to 100, an
unknown contour key and a contour distance that is not above 0 and at most
4,000,000 pt refuse the result and are named in `plugin.info`'s `lastError`.

Plug-ins of every kind take a gradient `aspect` from 0.005 to 327.67, as the
gradient commands do, instead of 0.01 to 100. A filter, tool, generator or
importer that gives a contour gradient a distance out of range has its output
refused. A filter, a tool or a painted effect may return an aspect or a distance
out of range that a gradient it was given already has. Gradients of other kinds
do not use a contour, and lose one whose distance is out of range.
