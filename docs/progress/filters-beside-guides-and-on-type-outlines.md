# Raster filters leave guides out and lay their patterns on the outlines of type

- On the canvas, a raster filter on a group or layer runs on the art without the paths made into guides and the template layers in it, as in an export. They are drawn beside the filtered picture, in their own color and at their place: a member above a guide hides it where the member draws without the filter. Filters that go by the tones of all the art, such as Bas Relief, Photocopy and Reticulation, look on the canvas as they do in an exported file.
- A guide or a template layer still goes through the filter where taking it out of the art would change the picture around it. Gaussian Blur, Feather, shadows, glows and Rasterize without a filter draw guides and template layers as before. The filter keeps all of them when one is:
  - in a symbol instance or a live object inside the filtered group or layer, or in a group or layer in it that has an appearance of its own
  - beside other members of a group or layer that has Knockout Group on, or of one in the filtered art that has an opacity below 100%, a blending mode other than Normal, Isolate Blending or an opacity mask
  - between other members, where it or one of the members above it has a blending mode that reaches what is below it
  - below a symbol instance that overrides the look of its art or is recolored, with other members below the guide
  - in a clipping group whose clipping path has a stroke, has a fill and effects, or is type with a fill
  - in art that changes more than 31 times between guides and other members, from the bottom of the stack to the top
- Filters that lay a pattern, such as the cells of Stained Glass, the dots of Color Halftone and the grain of Grain, place it on live type by the outlines of the letters. Type keeps its cells when Create Outlines, Expand, Break Link or a Transform effect after the filter makes outlines of it. In a document from an earlier version, the cells on live type move once, to their place on the outlines. Radial Blur, De-Interlace and effects beside Rasterize or an SVG filter go by the layout box of the type.
- A blend object that is the whole art of a symbol, an opacity mask, a brush or a thumbnail shows its see-through steps as its Knockout Group setting says, as it does in the document.

Tests

- `crates/render/src/fx/painted/tests.rs`: `a_filter_draws_art_beside_a_guide_or_a_template_as_an_export_does` with all filters, `a_guide_in_filtered_art_keeps_its_color_and_its_place`, `a_filtered_path_covers_the_guide_below_it`, `guides_are_taken_out_of_the_art_around_them`, `a_filter_draws_type_as_its_outlines`, `a_filter_draws_an_instance_of_a_symbol_that_holds_type_as_its_art`, `the_outlines_of_filtered_type_are_measured_once`, `type_keeps_its_layout_box_under_effects_that_lay_no_pattern_on_it`
- `crates/render/src/tests/knockout.rs`: `a_blend_that_is_all_the_art_of_a_symbol_or_a_mask_keeps_its_steps_knocked_out`

Headline numbers unchanged.
