Click a Find or Replace color chip to make that field active. Each side also has a clear button that empties only that
side's color condition. The Swatch Strip and the dockable
Swatches panel can then set the field from a solid color swatch or None without painting the art. Choosing a gradient
or pattern swatch leaves the field as it is and shows a status message. A second click on the chip opens the Color
Picker. The eyedropper samples the canvas, or the screen when released outside the window. The first Escape turns off
an armed eyedropper, and the next Escape ends the active field. Clicking outside the active field and its picking
areas or switching documents also ends the field. The swap button exchanges the Find and Replace colors.
The notice under the buttons names the color that was set last. It follows a swap or a renamed swatch, and goes when the
color is cleared or its condition is removed.

A picked CMYK color finds art by its ink values. A global or spot swatch finds the art linked to it. From Selection
preserves a selected paint's swatch link and tint. `art.find` and `art.replace` accept `{swatch, tint?}`, with tint
available only for global, spot and tint swatches. A tint swatch uses its own percentage when `tint` is left out. With
`includeTints` on, a linked swatch matches every tint of its base. In a CMYK document, `art.replace` converts a directly
specified RGB replacement color to CMYK and keeps a named swatch's color model.
