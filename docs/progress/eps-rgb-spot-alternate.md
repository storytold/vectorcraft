# Spot colors defined in RGB in EPS files

EPS export and PostScript printing give a spot color's Separation space an RGB alternate when a plain fill of the same color is written in RGB. This applies to an RGB document written in RGB, and to a color defined in RGB, or in Lab while the Spot Colors options use Lab values. The color's fills, strokes, gradients and colorized images then show the color of a plain fill. Its plate and its name do not change. For a Lab color the match holds at 100%: a lower tint is mixed in RGB, and a plain fill of that tint is mixed in Lab.

At Level 3, a gradient that mixes a spot color with CMYK or gray stops, or with another spot color, is written in a DeviceN space. At Level 2 it is written in process colors without the spot ink, and so is one with stops other than white that are written in RGB, at both levels. A DeviceN space has one alternate for all of its inks. It is RGB when every ink is a spot color with an RGB alternate: each ink's tint multiplies the light the others leave, in RGB, or in CIE X, Y and Z when every ink of the gradient is defined in Lab. An RGB document's canvas uses X, Y and Z for the same gradients. The alternate is CMYK when the space also has a process ink or another kind of spot color.

A Classic gradient of spot colors that all have an RGB alternate shows two neighboring inks printed over each other at both levels, as the canvas and PDF export do. At Level 2 the bands have those colors in RGB. Halfway from RGB 0, 0, 0.3 to RGB 0, 0.3, 0 the color is 0.25, 0.325, 0.325. A Classic gradient that EPS writes without its spot inks shows the overlap of two neighboring spot colors in CMYK too, when either is defined in CMYK. A DeviceN space with a CMYK alternate mixes the ink amounts of its stops evenly.

The alternate stays CMYK in a CMYK document, in an export that writes RGB colors as CMYK (the default of `document.exportEps`), and for a spot color named Cyan, Magenta, Yellow or Black, which prints on that process plate. These rules are VectorCraft's own.

Tests: `crates/eps/src/tests.rs`.
