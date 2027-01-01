# PDF export: white in the art of an overprinting brush knocks out

With Discard White Overprint on, a white fill, stroke or character in the art of a brush on an overprinting stroke now knocks out in PDF, PDF/X and `.ai` files, as in printed separations (#16167). Before, a CMYK white was written as `0 0 0 0 k`, which keeps the inks below it where the art overprints, so the white was not there at all.

- It is written as 0% of the `/All` colorant, which clears every plate, spot inks included.
- It applies to white in CMYK, RGB and Gray in files that blend in CMYK, and to 0% of a spot ink in any file. A spot ink that is white overprints as before, and white in the tiles of a pattern is written as before.
- With the setting off, white leaves the inks below it.
- A see-through gradient mesh of grays alone, in the art of a brush on an overprinting stroke of an RGB document, stays gray in a file with a CMYK destination, as an opaque one does. Before, its pieces were written as black ink, which can look lighter on screen. The plates are the same.
- A PDF opened without its editing data gives these whites as 0% of Registration.
