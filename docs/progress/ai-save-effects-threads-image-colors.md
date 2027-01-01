# Effects, threaded type and image colors in saved .ai files

## Gaussian Blur

The editing data for other apps keeps a [Gaussian Blur](https://helpx.adobe.com/illustrator/using/effects.html) live on groups, clipping groups, symbol instances, gradient meshes, blends, envelopes and the pieces of a group whose Pathfinder effect is written applied, as it did on paths, compound paths and type. These objects were written without the blur, with the warning about live effects. The style's setting has no place for a blur in linear light, which is still left out with that warning.

Tests: `symbol_instances_and_clipping_groups_keep_their_live_effects`, `gradient_meshes_blends_and_envelopes_keep_their_live_effects`, `a_group_of_live_art_keeps_its_live_effects`, `a_group_with_effects_keeps_them_around_type_images_and_members_with_effects`, `an_envelope_of_type_keeps_its_live_effects`, `the_effects_beside_an_applied_pathfinder_effect_stay_live` and `an_applied_pathfinder_group_a_style_cannot_hold_is_warned_about` in `crates/eps/src/ai_editing/tests.rs`, `groups_and_type_have_pixels_in_their_looks` in `crates/eps/src/ai_editing/tests/effect_pixels.rs`, `a_blur_in_linear_light_stored_as_a_number_has_no_style_of_its_own` in `crates/eps/src/ai_editing/writer/styles.rs`.

## Frames of a threaded story

When an export holds only some of a story's frames, formats that support type keep each frame as they keep other type, with its lines where they are in the document. Other formats draw it as the document shows it. This applies to each artboard's own file (`separateArtboards`), Export Selection, `selectedOnly`, `assets.export` and Export for Screens. The editing data of an `.ai` file leaves out list attributes with a warning, as it does for other type. It also has outlines of area type that wraps around an object that the file doesn't hold.

- Frames that follow each other in the story stay threaded, unless they need different indents for a paragraph that they share.
- A paragraph that goes on from a frame that the file doesn't hold gets the indents of its later lines and no list marker.
- A numbered paragraph gets the number it shows as its start number when a frame that the file doesn't hold counts toward it. A start number is at most 999,999,999.
- A repeat mark that is drawn as a character of the frame before (Kurikaeshi Moji Shori) becomes that character, with the tracking that makes it as wide as the mark. When the mark is alone on its line, an aligned line moves by the difference in the two characters' widths, and a custom Kinsoku set that keeps the character off the end of a line can change the break after it. In a composite font with a custom character set that holds only one of the two characters, the character is set in the font of its own set.

The editing data has no threads in symbols, pattern tiles and opacity masks. Type there that was made from a frame of a story is written in the same way. So is each frame in a version 7 `.ai` file, where every frame is a text object of its own.

A list paragraph without a direction of its own takes the direction of the text in each frame. When such a paragraph starts in a frame that the file doesn't hold, neighboring frames with text in two directions need different indents for it. These frames are not threaded in the file, and each one keeps its look.

A polytonic Greek paragraph that continues outside the frames in the file can hyphenate differently when the file is opened, because its breaks depend on letters that the file doesn't hold.

Tests: `frames_taken_out_of_a_story_show_what_they_showed`, `a_frame_taken_out_of_a_numbered_list_keeps_its_numbers`, `a_list_paragraph_set_in_two_directions_keeps_its_look_in_frames_taken_out_of_their_story`, `a_repeat_mark_keeps_its_look_in_a_frame_taken_out_of_its_story` and `a_frame_taken_out_of_its_story_keeps_the_font_its_file_carried` in `crates/text/src/thread/tests.rs`, `a_copy_without_a_frame_of_a_thread_threads_the_neighbors_that_are_left` and `a_copy_keeps_opposite_direction_list_continuations_in_separate_frames` in `crates/engine/src/cmd/threads/tests.rs`, `artboard_files_hold_their_frames_of_a_story_as_type` in `crates/engine-tests-files/src/tests/saveoptions.rs`, `export_selection_of_a_threaded_frame_keeps_its_lines` in `crates/engine-tests-files/src/cmd/fileio/tests_selexport.rs`, `type_made_of_a_frame_of_a_thread_keeps_its_lines` in `crates/eps/src/ai_editing/tests.rs`, `a_frame_of_a_thread_is_written_with_what_it_shows` and `an_outlined_frame_of_a_thread_keeps_its_lines` in `crates/eps/src/legacy_ai/tests.rs`.

## Image colors

The editing data holds gray samples in sRGB without a profile, including for images tagged with the document's own RGB profile. An image whose equal numbers show a color in its profile uses RGB samples.

The preview of a linked image, which the file shows while the linked file is missing, is written with straight alpha, as other files of the format hold it. Its translucent pixels were written with their colors multiplied by the alpha, which other programs draw too dark. The header comment `%%VectorCraftPlacedPreviews: StraightAlpha` marks such data. Data that VectorCraft wrote without the comment is still read with multiplied colors.

Tests: `tagged_images_are_written_in_the_colors_they_show`, `a_gray_image_in_the_documents_wide_profile_opens_showing_the_same`, `equal_rgb_samples_keep_their_tint_in_images_and_linked_previews`, `a_linked_images_preview_has_straight_alpha_and_earlier_data_keeps_its_colors` and `a_smaller_preview_takes_no_color_from_clear_pixels` in `crates/eps/src/ai_editing/tests.rs`, `a_placed_files_preview_keeps_the_colors_of_its_translucent_pixels` in `crates/eps-read/src/import/ai/tests.rs`.
