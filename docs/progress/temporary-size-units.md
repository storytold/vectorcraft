# Preference to choose a unit for W and H from their menu

Preferences › Units › Options › Right-Click W or H to Choose a Unit (`sizeUnitMenu`) is VectorCraft's own preference, off by default. With it on, a right click on W or H, or the Menu key or Shift+F10 in the field, lists the units in place of the text editing commands. The keyboard shortcuts for those commands still work in the field.

The unit applies to both W and H, and a status message for screen readers names it. The Transform panel, the Properties panel, the Control bar and Crop Image's box share the choice for the same selection. The Artboard tool's fields keep a separate choice for the same artboards. X and Y keep the General unit. The drawing, the document's units and the undo history do not change.

Changing or clearing the selection ends its choice even when the fields are hidden. Selecting other artboards ends their choice; locking one of them does not. Revert ends both choices. Changing the General unit or turning the preference off ends both choices, even when the fields are hidden. Picking the General unit from the menu ends the choice for those fields. Undo and Redo keep the choice while the selection stays the same. The choices are temporary.

Other length fields, such as Stroke Weight and Corner Radius, do not list units.

Tests include `a_unit_picked_for_w_and_h_lasts_with_the_selection_in_the_panel_and_control_bar`, `a_hidden_control_bar_size_choice_expires_between_draws`, `the_control_bar_shows_the_unit_picked_in_the_transform_panel`, `the_selection_and_artboard_keep_separate_size_units`, `the_artboards_unit_follows_the_selected_artboards_and_not_their_locks`, `a_document_read_again_shows_its_artboards_in_the_general_unit`, `a_unit_picked_for_some_anchors_does_not_carry_to_others`, `the_artboard_tools_height_offers_units_from_the_keyboard`, `picking_the_general_unit_or_changing_it_ends_the_choice`, `w_and_h_keep_their_edit_menu_with_the_unit_preference_off` and `the_crop_box_takes_a_unit_picked_for_its_width`.
