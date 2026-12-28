# PDF export: white in the art of an overprinting brush knocks out

With Discard White Overprint on, a white fill, stroke or character in the art of a brush on an overprinting stroke now knocks out in PDF, PDF/X and `.ai` files, as in printed separations (#16167). Before, it was written as `0 0 0 0 k`, which keeps the inks below it where the art overprints, so the white was not there at all.

- It is written in DeviceGray, or as a tagged gray in PDF/X-3 and PDF/X-4, which sets every process plate. A 0% color of the Gray model already was.
- It applies to white in CMYK, and to RGB white where the file writes it in CMYK. A spot ink that is white overprints as before.
- With the setting off, white leaves the inks below it.
- A file opened without its editing data gives these whites as Gray.
