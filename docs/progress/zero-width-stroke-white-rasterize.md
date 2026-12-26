# White Rasterize on a stroke with a weight of 0

A Rasterize with a white background and without Create Clipping Mask now also draws on a visible, painted stroke with a weight of 0, on type and on the frame of area type as on a path. So does an SVG filter that can be read and that creates pixels without painted input, such as a flood or turbulence. Type used as a clipping path keeps that background, and Use Preview Bounds and Expand Appearance take it in.
