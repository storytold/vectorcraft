# The Find and Replace eyedropper turns off after a pick in a panel

The eyedropper of a Find or Replace color turns off when its field takes a color from a swatch, a recent color, a color
dropped on the field or OK in the Color Picker. The field stays active. A gradient or pattern swatch, a color dropped on
the other field and Cancel in the Color Picker leave the eyedropper on.

A color that the field takes while the eyedropper is dragged over the canvas stays. The rest of that drag samples nothing,
and its release turns the eyedropper off. The drag also ends when another view of the document replaces that canvas.

Screen readers say that the eyedropper is off when it turns off without its button: after a pick, with Escape and when its
field is no longer active.
