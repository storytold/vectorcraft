# Gradients in several inks opened from EPS files

Opening an EPS or PostScript file without its native document keeps the colors between the stops of a linear or radial gradient in several inks (a DeviceN space). Where the tint transform does not mix the colors of two stops linearly, the gradient opens with more stops between them.

Test: `a_gradient_between_two_spot_inks_defined_in_rgb_opens_with_its_colors_between_the_stops` in `crates/eps/src/tests.rs`.
