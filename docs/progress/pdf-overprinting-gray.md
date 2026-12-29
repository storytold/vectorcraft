# PDF export: an overprinting gray keeps the inks below it

A fill, stroke or character with a solid color of the Gray model that is set to overprint is written as black ink (`0 0 0 k` in DeviceCMYK) in PDF, PDF/X-1a and `.ai` files, and in PDF/X-3 and PDF/X-4 files whose CMYK colors are DeviceCMYK (#15139). Before, it was written in DeviceGray, which readers and RIPs overprint by setting the other process inks to none, so it knocked out what was below. Separations Preview and printed separations already showed it overprinting.

- It applies to CMYK documents, and to RGB documents whose colors are converted to a CMYK destination. Other RGB files have no inks to keep and stay as they were.
- Files that tag their CMYK colors with a profile stay as they were too.
- The art of a brush on an overprinting stroke overprints with the stroke, its grays now too. A gray over other art of the same brush leaves the inks of that art, as CMYK black there and printed separations do. With Discard White Overprint on, a 0% gray in that art still knocks out, as in printed separations.
- With Discard White Overprint off, an overprinting 0% gray leaves the art below as it is, as an overprinting CMYK white does.
- Grays that don't overprint are still DeviceGray.
