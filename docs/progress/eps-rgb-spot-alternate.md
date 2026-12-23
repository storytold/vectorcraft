# Spot colors defined in RGB in EPS files

EPS export and PostScript printing give a spot color's Separation space an RGB alternate when a plain fill of the same color is written in RGB. This applies to an RGB document written in RGB, and to a color defined in RGB, or in Lab while the Spot Colors options use Lab values. The color's fills, strokes, gradients and colorized images then show the color of a plain fill. Its plate and its name do not change. A tint of a Lab color is mixed in RGB.

A DeviceN space has one alternate for all of its inks. It is RGB when every ink is a spot color with an RGB alternate: each ink's tint multiplies the light the others leave. It is CMYK when the space also has a process ink or another kind of spot color.

The alternate stays CMYK in a CMYK document, in an export that writes RGB colors as CMYK (the default of `document.exportEps`), and for a spot color named Cyan, Magenta, Yellow or Black, which prints on that process plate. These rules are VectorCraft's own.

Tests: `crates/eps/src/tests.rs`.
