# Separations: blends between overprinting objects print tints

The steps of a blend between two overprinting objects print the tints of both inks on separations, as Separations Preview shows them (#15088). Before, each plate printed solid steps of its ink up to the middle and nothing after it.

- A plate leaves out an overprinting fill or stroke that has none of its ink, so that it doesn't knock out what is below. In a blend such a key now counts as 0% of the ink, and the steps go from one amount to the other. The key itself stays out of the plate.
- It covers fills, strokes, characters, gradients and Fill to Stroke as Rings steps, with process and spot inks, in PDF and PostScript separations.
- Against a key that has none of the ink either and knocks out, the steps still switch halfway from knocking out to leaving the plate as it is.

A blend with a pattern still switches halfway, as in composite output.
