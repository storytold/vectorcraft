# Parametric path relations

A relation tells two parts of a drawing how to move together. A driving dimension gives a part a size. A reference dimension displays the result of the other rules.

Turn on **Preferences → Selection & Anchor Display → Drawing → Parametric Relations** to use these tools. They’re off by default. Saved rules still apply when the tools are off.

## Try two strokes

1. Draw two straight paths of different lengths. Give them different slopes.
2. Use Selection to click one stroke and Shift-click the other. Choose **Object → Relations → Equal**. Both strokes now have the same length. Their directions can still differ.
3. Click away. Press **Option+D** on Mac or **Alt+D** on Windows and Linux. Click the first line, click above it to place the dimension, enter `120 pt`, and press Return. Both strokes resize. The tool stays active until Escape.
4. Press Escape to exit the dimension tool. With **Direct Selection**, click one endpoint of the other line and Shift-click the other endpoint. Open **Window → Parametric Relations**, choose **Distance**, check **Reference only**, then click **Place on canvas** and click below the line. The readout appears in parentheses.
5. Save a VectorCraft document, reopen it, and change the driving value. Both lengths follow it. Undo restores both.

## Choose what stays linked

- Use **Direct Selection** for individual anchors. In the panel, **Pick on canvas** lets you choose a segment of a longer path. The Object menus and Properties icons reflect the selection. Hover over an icon for its name.
- On Mac, hold **Control+Command** before dragging, then release on a relation in the wheel. Ordinary Command gestures retain their selection behavior. Open **Relation Wheel** from the menu to use the arrow keys. Press Enter or Space to choose a relation, or Escape to cancel. The same actions are available in **Object → Relations** and **Object → Dimensions**.
- Select a point and a line for **Coincident** or **Midpoint**. Select two strokes and the mirror axis last for **Symmetric**. Pick four corners in perimeter order for **Parallelogram**.
- For two curves, **Spline contact** joins their nearest ends. **Tangent** also aligns the directions. **Smooth curvature** also matches the bend.
- In **Parameters**, set `width` to `40 mm` and use `width / 2` as a dimension. Change the parameter to update any dimensions using it. Use **Drawing rules** to remove a constraint. Removing a rule keeps the current shape.
- Drag a label to reposition it. The menu beside the eye filters measurements by type and controls relation icons. The eye hides the overlays together, then restores your choices.
- Turn on **Auto Relations** for the Pen to save suggested rules as you draw. The preference starts off. Turning it off leaves existing rules in place.

## Automation and limits

Use `parametric.inspect` to read the current picks, applicable operations, rules, values and measurements. With the two paths selected, run `parametric.edit` with `{"action":"add","kind":"equal"}`. To set the example parameter, use `{"action":"parameter","name":"width","expression":"40 mm"}`. Select one path and run `{"action":"add","kind":"distance","expression":"width / 2"}`.

The drawing stores rule data under `vectorcraft.parametric.v1`. Keep a native copy for future edits. Exports carry the resulting artwork. If a constraint conflicts with a change or an anchor edit would invalidate the references, the edit can be rejected. Remove the affected rule before changing the path structure.

Older versions can save a changed path without updating its rules. When a path has a different anchor count or has opened or closed, **Drawing rules** flags the affected entries. Remove each flagged rule, then select the intended features and reapply the rules. An older editor can also reorder anchors without changing their count. Check the attachment points before continuing.

If VectorCraft cannot read a sketch or it exceeds the supported size, ordinary artwork edits remain available. The original sketch data is preserved, but its rules are inactive. Keep a copy of the original drawing and use a compatible version to edit those rules.
