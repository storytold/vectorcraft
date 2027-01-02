# PDF import: overprinting and conic gradients keep their colors

- A CMYK drawing with an overprinting gradient in an object with a blend mode opens as a CMYK document again. Colors in a `DeviceN` or `Separation` space of process plates alone count as CMYK when PDF import chooses the color mode of the document. The colors inside an alpha soft mask do not count, because only their opacity shows.
- A conic gradient on a path that PDF export draws in parts comes back as conic gradients, one for each part. So does a conic gradient whose center is on an edge or a corner of the object. Before, such a shading could open as one flat color or with wrong colors, because its area extended past the center by a tiny strip.
