# Spot gradients that EPS and PDF files write without their inks or as images

An EPS file that writes a Classic gradient between two spot inks in process colors, as at Level 2, shows the two inks printed over each other, as the canvas does. Halfway from C0 M20 Y80 K10 to C100 M0 Y100 K0 the color is C50 M10 Y70 K5.

A stop in [Registration] prints its tint on every plate. PDF export, and EPS export at Level 3, write such a gradient in a DeviceN space of the process inks and every spot ink of the document. This applies to shadings in both formats, and to gradient meshes and images in PDF. The colorant `All` can't be in a DeviceN space (ISO 32000-1, 8.6.6.5), so the space names each ink. When those inks are more than one space holds, or a PDF image in all of them is larger than the memory limit, the gradient keeps the inks of its own stops, and the export warns that one or more spot plates go without Registration. It also warns where the gradient is written in process colors. A document without spot inks has the same file as before.

EPS writes a gradient mesh as flat pieces. A patch whose points have one swatch, or that swatch and paper white, keeps it. The pieces of a patch that mixes Registration or a spot ink with another color are in process colors, and the export warns: about Registration when the document has a spot plate, and about the spot ink. A composite print job has no plates and gives neither warning.

An amount of an ink that isn't a finite number prints no ink, and the stops beside it keep their amounts.

The image of a gradient is at most 4,096 pixels a side in PDF and 512 for a freeform gradient in PDF and EPS. When the whole painted area would need more, the image covers only what the page shows of the area, bleed included, with one point around it. The gradient stays where the canvas has it. An image within the limit covers the whole area. The path of a clip group doesn't make the image smaller.

Tests: `crates/eps/src/tests.rs`, `crates/pdf/src/tests/spot_gradient_images.rs`, `crates/pdf/src/tests/mesh_export.rs` and `crates/color/src/gradient/image.rs`.
