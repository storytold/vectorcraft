Resize Changes Copy Count in the Repeater panel and in Repeater Style's Adjustment dialog (`resizeChangesCount` of `object.repeater.make` and `object.repeater.options`) is a choice of each Repeater, saved in the file. When it is on, resizing a Repeater with Grid geometry and no template with its bounding box (turned or not), the Scale tool or the Transform panel's W and H resizes only its boundary: the cells keep their size, spacing and angle, so more or fewer copies fit instead of the copies stretching. The shapes it repeats and its own strokes and effects keep their size, and with Fixed Tile Count on the steps between copies are fitted to the new boundary. `object.transform`, `object.scale`, `object.setBounds`, `object.transformEach` and `object.transformAgain` take `repeaterExtent?: bool` to choose this per command; other values are an error. A turn, a skew, a reflection, another geometry or a Template Repeater still scales the whole Repeater.

A new Repeater starts with the preference `repeaterResizeChangesCount` (off by default), which the same checkbox sets while no Repeater is selected. It has no row in Preferences; a search there leads to the Repeater panel. A Repeater from a file saved before the choice existed follows the preference of the person who opens it until its first resize or changed option, and then keeps that value as its own in the same undo step.

With Clipped Content off, the drawn size changes as whole copies come and go. When a smaller boundary still
draws the same oversized box, `object.setBounds` doubles the boundary scale up to the original size. It keeps
a larger sample only if both it and the next sample draw the same width and height. If the original size
matches, it keeps that size. A proportional resize checks the larger boundary against the layout work limit once,
and another resize checks each axis in turn. A larger boundary past the limit is not used, and the fit found
before that check stays. Transform Each's Absolute sizes apply one resize ratio per axis per object and can
leave a drawn size that differs from the one asked for.
