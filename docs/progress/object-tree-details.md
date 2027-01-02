# Boxes, clicks and blends follow the art that is drawn

- A blend with rings draws rings only between keys with the same color adjustments. Other keys keep their filled steps, each with the adjustments of the nearer key.
- On an open key that a blend closes, a pen bearing or rotation half a turn from its start goes counter-clockwise on the closing segment, as between other samples.
- A CMYK TIFF with a large strip opens with its inks when one row still fits into memory beside 8 MiB for the copy that is shown.
- In a document whose page is a knockout group, the art of an opacity mask or pattern that is being edited takes no part in the knockout, also when its layer is a sublayer.
- A symbol instance that takes away the fill of a layer or group around a clipping path no longer counts that path for the bleed and the art's bounds.
- A resize of only the boundary of a Repeater also turns the envelopes in the linked opacity mask of the boundary from where they are drawn.
- Pixels near the edge of a freeform gradient of Lab colors mix inks, as the pixels farther in do.
- An inline graphic that is too large to measure no longer makes the next ones measure the art again that was measured before it.
- The box of an envelope's type leaves out how far a contour fill of a clipping path reaches past the clip, and takes a group that clips to where its members overlap by that overlap, also beside type.
- An image in a clipped Repeat, blend or envelope counts as shown where the object draws it, and wherever the clip is when the image is under a clipping path in the object that is type or has effects.
- An image in a symbol does not count as shown in clips that do not meet, also when its instance is in a Repeat, blend or envelope, has 9-slice guides or is in perspective.
- An image under a clipping path that is a blend, a flipped Repeat or an envelope of a flipped Repeat counts as shown where that path draws past its own box.
- A click hits clipped art through the letters of type on a path that is not laid out yet, as a marquee does.
- The box that decides whether a click is near type on a path that is not laid out yet takes in the size and shift of its inline graphics.
- An envelope of a symbol instance no longer changes the measured box of the objects beside it, in a group, layer or blend. A slice of a Repeat in a compound path covers all its copies.
- A pattern that only a hidden fill or stroke uses does not count as overprinting.
- A pattern or gradient fill far from the page's origin keeps its thin side when it is cut for a file.
- A click near an arrowhead with a notch hits the part that the fill leaves, also when a nearer part is cut off.
- A hex grid reads its angle from a hexagon whose handles pass a corner while its edges do not.
- Only a group of straight, unfilled lines counts as the trim marks of a sliced object.
- The corners of a turned or mirrored instance of a Repeat are those of the copies it draws.

Tests: `crates/doc/src`, `crates/engine-tests-draw/src/tests/clip.rs`, `crates/engine-tests-draw/src/tests/turnedkeys/envelopes.rs` and `crates/engine-tests-files/src/cmd/fileio/tests_pdfx.rs`.
