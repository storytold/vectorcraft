# Hard edges of flattened overprinting stencils

Flatten Transparency with Preserve Overprints can keep a colorized grayscale image in its spot ink and make it opaque for print output. A black-and-white stencil kept this way must retain its binary ink coverage when magnified in Overprint Preview and Separations Preview. The PDF and PDF print output retain the same binary samples and ask viewers to draw them without interpolation.

Ordinary opaque images in one ink, grayscale tints, and images with source alpha continue to use their normal interpolation. Reducing the image still uses the established filtered sampling. The normal composite canvas and the underlying overprinted ink keep their existing appearance.
