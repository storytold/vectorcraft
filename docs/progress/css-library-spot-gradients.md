# CSS swatch libraries show spot ink mixes in Classic gradients

CSS swatch libraries now add stops where neighboring stops of a Classic gradient use two spot inks. The added stops show the inks printed over each other in RGB and CMYK documents, even when the inks are absent from the saved swatches. CSS already represented midpoints and mix curves as stops when they fit the stop limit. Perceptual and hue gradients keep their own mix.

CSS and `.gpl` libraries also write a Lab spot color as its CMYK equivalent when the Spot Colors options use CMYK values, as the Swatches panel and the art show it. `.vcswatches` and `.ase` files keep the Lab values. Libraries and the CSS of objects use the color profiles of their own document, also right after a command in another session.

Tests compare the saved CSS gradient with the canvas's colors in both color modes, on its own and in a color group, and check that long gradients keep a moved midpoint within the stop limit, including when they repeat. They also check a Lab spot color in CSS, `.gpl`, `.vcswatches`, and `.ase` files with both Spot Colors settings.
