Files read in parts hold less of what they don't use, and say what went wrong. No limit changes its value.

- **PDF:** an object that a later revision frees stays out of the page that is read from a large file on disk ([ISO 32000-2](https://pdfa.org/resource/iso-32000-2/), 7.5.4).
- **EPS:** the native document of a file whose data lines were joined is read 64 KiB at a time. A DCS file is recognized when more than 64 KiB of spaces come before a plate's name. ASCII data with an invalid character, and fax data with an invalid code in its first row, are errors without reading the rest of the file.
- **PSD:** an ICC profile of more than 16 MiB, which is not used, is not held whole. `document.psdInfo` canceled in the slices of a file held in memory is a cancellation.
- **JPEG XL:** only the resolution's tags and values are read of the EXIF block.
- **TIFF:** the free memory has to hold the copies of the XMP packet and the text tags too, for an image read a group of rows at a time.
- **`.pcraft`:** without the memory for the canvas its layers are combined on, the file's preview opens with a note.
- **FreeHand:** gradient stops, the copies that blends in perspective work on and the pixels of a Pixar picture count toward the memory that is asked for. An allocation that fails is a memory error.
- **Native files:** the anchors of custom arrowheads on edited Shaper faces and edges count when a document is checked before it is saved.
- **User Defined libraries:** the log names each swatch, graphic style or brush library file that is skipped, with the reason.

Tests include `an_object_that_a_revision_frees_is_not_brought_back`, `a_long_data_line_is_held_in_pieces`, `only_ascii_data_that_can_go_on_counts_as_cut_short`, `fax_data_damaged_in_its_first_row_is_not_read_on`, `a_profile_too_large_to_use_stays_on_disk`, `psd_info_canceled_in_the_slices_is_a_cancellation`, `the_resolution_of_a_large_exif_block_is_read_by_itself`, `a_large_tiff_needs_room_for_its_xmp_and_text_copies`, `a_canvas_without_the_memory_for_it_leaves_the_preview`, `gradient_stops_are_charged_for_their_size`, `the_copy_of_a_blends_ends_is_charged_while_it_is_held`, `a_pixar_picture_needs_the_memory_for_its_pixels`, `the_read_size_counts_the_arrowheads_of_shaper_edits` and `a_skipped_user_library_is_named_with_the_reason`.
