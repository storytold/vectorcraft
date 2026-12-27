# Placed images show their pixels when zoomed in

Preferences › User Interface › Canvas › Display Bitmaps as Anti-aliased Images (`smoothBitmaps`, #10712) is off by default. The canvas draws each pixel of a placed or embedded image that is drawn larger than its pixels as a hard-edged square. An image drawn smaller than its pixels stays smooth. With the setting on, the canvas smooths every image. The setting does not change exports.

Preferences saved by an earlier version hold the old default, on. They are switched to off once, the first time this version reads them, and are saved with `defaultsVersion` 1. The setting is kept after that. An earlier choice to keep the setting on cannot be told from the old default, so it has to be made again.
