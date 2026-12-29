# Pure CMYK black shows as rich black by default

Preferences › Appearance of Black › On Screen (`blackOnScreen`) is Display All Blacks as Rich Black by default, and Printing / Exporting (`blackOutput`) is Output All Blacks as Rich Black. Pure CMYK black (black ink alone at 100%) shows as RGB black on the canvas, in RGB raster exports and in Print as Bitmap, as the [public help](https://help.adobe.com/archive/en_US/illustrator/cs4/illustrator_cs4_help.pdf#page=123) describes it. The document's colors and CMYK exports do not change.

Preferences saved by an earlier version hold the old default, `accurate`. Both settings are switched to `rich` once, the first time this version reads them, and are saved with `defaultsVersion` 2. The settings are kept after that. An earlier choice of `accurate` cannot be told from the old default, so it has to be made again.

With rich black, the canvas of an RGB document shows a placed document from the bitmap made in the background, as it does with Display All Blacks Accurately, and the bitmap shows pure black as the canvas does. In a CMYK document, a frame without a pixel of pure black ink is drawn without the extra pass that rich black needs.
