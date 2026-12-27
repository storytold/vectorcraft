# Spot colors defined in RGB in legacy .ai files

A legacy version 7 `.ai` file of an RGB document keeps a spot color as an RGB custom color when a plain fill of the same color is written in RGB. That is a color defined in RGB, or in Lab while the Spot Colors options use Lab values. Fills, strokes, type, gradient stops and black-and-white colorized images in the color use it, and the file opens with a spot swatch of the same RGB values. For a Lab color the match with a plain fill holds at 100%: a lower tint is mixed in RGB, and a plain fill of that tint is mixed in Lab.

The [File Format Specification, version 7.0](https://web.archive.org/web/2020/http://mercator.elte.hu/~saman/hu/okt/AI7FileFormat.pdf) has these colors in §5.4.1 (`red green blue name tint 1 Xx`, and `XX` for a stroke), §3.5.2 (color stop style 4) and §2.1 (`%%RGBCustomColor`).

The color stays a CMYK custom color (`x`, `X`, stop style 3, `%%CMYKCustomColor`) in a CMYK document, and when it is defined in CMYK or gray, or in Lab while the Spot Colors options use CMYK values. The choice between the two kinds is VectorCraft's own rule.

Tests: `crates/eps/src/legacy_ai/tests.rs`.
