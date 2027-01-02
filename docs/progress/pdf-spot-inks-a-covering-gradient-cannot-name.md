# PDF export: spot inks that a covering gradient can't name

A gradient or gradient mesh with a spot ink that covers other art of an overprinting brush stroke or pattern tile sets the plates of the other spot inks of that art at 0%, where the file can name them beside its own. Where the file can't name such an ink, the ink still prints through the gradient, with a warning.

When the covered inks don't fit in the largest gradient image, the image has only the gradient's own inks. When the gradient's own spot inks don't fit either, the image is in process colors, without a spot plate and with a warning.

The other rules are in [gradients cover the spot inks of other brush art](pdf-gradients-cover-spot-inks.md) and [spot gradients over other brush art](pdf-spot-gradient-over-brush-art.md). These rules are specific to this application.

Tests: `covered_spot_inks_that_a_gradient_can_not_name_are_reported` and `a_covering_gradient_image_at_the_size_limit_keeps_its_ink` in `crates/pdf/src/tests/gradient_overprint.rs`.
