# Contour gradient corners

An outward contour gradient can pass the corners of a shape in a round band, as before, or run to
a sharp point. The Gradient panel shows the two choices while the direction is Outward, and
`paint.editGradient`, `paint.setFill` and `paint.setStroke` take `contour.corners`. A point is cut
off square 4 distances from its corner. Exports, selection and visual bounds follow the points.
