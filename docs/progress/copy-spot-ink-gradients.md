# Gradients copied to other Craft apps keep the colors of the canvas

Between two neighboring spot inks of a Classic gradient, the canvas shows the two inks printed over each other. Copy offered other Craft apps only the two stops, which they mix evenly. The copied objects now hold stops that follow the colors on the canvas in RGB and CMYK documents, for fills, strokes and type, also in the art of a placed document. The path or type stays editable where the copied objects can carry the gradient, such as a linear fill. Gradients that run along or across a stroke, and shapes such as conic and diamond, still need fallbacks.

A gradient whose stops are in different color models is copied in RGB from an RGB document and in CMYK inks from a CMYK document, with a stop for each moved midpoint in CMYK. Before, it was copied in the model of its first stop, so a gradient from a gray to a color pasted in grays.

A copy adds at most 524,288 stops to its gradients. If an object exceeds that budget, the copy carries Craft objects only if the fallback picture fits the size and byte limits.

Not yet. When a placed document has a spot swatch with the name of a different swatch of the document it is placed in, a gradient in its copied objects can lose the overlap, as Expand unlinks that ink. If the two documents use different Spot Colors settings, the placed document's inks are mixed using the containing document's setting.

The SVG, PDF, PNG and other formats of a copy show Lab spot colors as their CMYK equivalents when the Spot Colors options of the document use CMYK values.

Tests compare the middle of a copied gradient with the canvas in both color modes and in a placed document. They also check mixed-model stops, a moved midpoint, the copied stop colors under both Spot Colors settings, and what happens when the copy runs out of room for added stops.
