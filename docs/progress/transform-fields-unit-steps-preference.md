# Preference for smaller steps in X, Y, W and H

Preferences › Units › Options › Smaller Steps for X, Y, W and H in Large Units (`transformUnitSteps`) is VectorCraft's own preference, off by default. With it on, the step of X, Y, W and H for the arrow keys, the wheel and a drag on the label is 0.1 in a document in Inches, Centimeters, Feet, Feet & Inches, Yards or Meters, and 1 in the other units. With it off, the step is one whole unit, as [the help page](https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/enter-values-in-panels-and-dialog-boxes.html) describes. The preference applies to the Transform panel, the Properties panel, the Control bar, the Artboard tool's fields and Crop Image's box.

Tests: `the_length_fields_step_by_their_units_own_step_with_the_preference_on`, `the_wheel_follows_the_step_preference_while_the_panel_is_open` and `the_crop_box_steps_by_the_units_own_step_with_the_preference_on`.
