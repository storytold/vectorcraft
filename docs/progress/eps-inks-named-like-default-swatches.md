# Spot inks named like a default swatch in EPS files

Opening an EPS or PostScript file without its native document keeps a spot ink a spot color when the ink has the name of a default swatch, such as Red or Bright Red. The ink's spot swatch takes the place of the default swatch, as a named color of an `.ai` file does, so the ink keeps its name and its plate. An ink named `[None]` or `[Registration]` leaves that swatch as it is.

Fills, strokes and gradient stops in a Separation space of Cyan, Magenta, Yellow or Black link to a spot swatch of that name too, which prints on that process plate and has no plate of its own. A tiling pattern whose name a spot ink has gets a numbered pattern swatch.

Tests: `crates/eps-read/src/import/tests_color_spaces.rs` and `eps_unread_object_takes_a_page_image_mask_with_its_ink` in `crates/eps-read/src/import/tests_native.rs`.
