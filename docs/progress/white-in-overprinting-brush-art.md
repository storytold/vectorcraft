# PDF export: white in the art of an overprinting brush knocks out

With Discard White Overprint on, a white fill, stroke or character in the art of a brush on an overprinting stroke now knocks out in PDF, PDF/X and `.ai` files, as in printed separations (#16167). Before, a CMYK white was written as `0 0 0 0 k`, which keeps the inks below it where the art overprints, so the white was not there at all.

- It is written as 0% of the `/All` colorant, which clears every plate, spot inks included.
- It applies to white in CMYK and to 0% of a spot ink in any file but PDF/A, where every color knocks out. It applies to white in RGB and Gray in files that blend in CMYK and in documents with a spot color. In another RGB document, such a white clears every plate as it is. A spot ink that is white overprints as before, and white in the tiles of a pattern is written as before.
- A contour gradient that can't be drawn as an image takes the color of its first stop, and a white first stop knocks out the same way.
- With the setting off, white leaves the inks below it.
- The art that a brush has of its own decides what overprints on a white stroke too: its colors leave the inks below them, and its whites knock out. Before, all of the art knocked out with such a stroke in PDF files, in Overprint Preview, in Separations Preview and in composite print with Overprints set to Simulate. Printed separations went by the art already. A calligraphic or bristle brush draws in the paint of the stroke and knocks out with it, as before, and so does art that is drawn in tints of that white.
- Composite print with Overprints set to Simulate darkens each fill and stroke of the art by itself, so a white in it covers what is below it. Before, it darkened the art as one picture, and the white was not there at all. The white of a gradient leaves what is below it there, as in Overprint Preview.
- A see-through gradient mesh of grays alone, in the art of a brush on an overprinting stroke of an RGB document, stays gray in a file with a CMYK destination, as an opaque one does. Before, its pieces were written as black ink, which can look lighter on screen. The plates are the same.
- A PDF opened without its editing data gives these whites as 0% of Registration.
