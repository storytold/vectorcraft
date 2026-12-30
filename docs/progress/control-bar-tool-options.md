# Tool and shape options in the Control bar

With the Selection tool, the Control bar shows the fields of the selected live shape, the same ones its own tool shows: corner radii and arc for a rectangle; arc for an ellipse; sides or points, ratio, roundness, randomness and arc for a polygon or star; segments, ratio and inner radius for a live spiral; the three angles for a 3D box. Several selected shapes of one kind share the fields. A value they do not share is blank, and a value typed there sets all of them. Each edit is one undo step, and it does not change the options of the shape's tool. The fields are left out when the selected objects are of different kinds or one of them is no live shape. Start and End work across different arc modes. Each shape keeps its other angle. A whole shape becomes a slice if its resulting angles leave a gap and stays unchanged if they span a full turn. A shape with an arc keeps its mode. Link switches the Single Corner Radius preference, as in the Transform panel, and changes no rectangle.

A value typed in a shape field and not finished is dropped when the selection, the document, the tool, or the shape kind changes. This also holds for the fields a shape tool shows.

These tools show their main settings in the bar:

- Pencil and Paintbrush: Fidelity, Fill new strokes (Fill new brush strokes) and Keep selected.
- Smooth: Fidelity and Smoothness.
- Blob Brush and Eraser: Size, Angle and Roundness.
- The Liquify tools: Width, Height and Intensity, which is dimmed while Use Pressure Pen is on.
- The Symbolism tools: Diameter and Intensity. The Symbol Sprayer has no Intensity.
- Shape Builder and Fill Area: Gap Detection and Gap Length.
- Live Paint Bucket: Paint Fills and Paint Strokes. Live Paint Selection: Select Fills and Select Strokes.
- Blend: Spacing with its steps or distance for new blends. With a blend selected, only the settings button shows, because the dialog then edits that blend.
- Magic Wand: Fill Color and its Tolerance. Eyedropper: Raster Sample Size.
- Scale: the preferences Scale Strokes & Effects and Scale Corners.
- Arc: Slope and Join to Open Path Ends. Line Segment: Join to Open Path Ends. Extend Path: Mode. Anchor Eraser Brush: Size and Tolerance.

The general Control bar options include a button such as *Eraser Tool Settings…* for tools with a settings dialog or panel. The button runs `tool.settings`. Tools with dedicated Control bar controls, such as Ellipse, Circle, Select by Path, and Rotate, open their settings from the toolbar. Scale shows only its two switches. A tool that has settings and none of the fields above, such as Flare, shows only the button. Gradient, Mesh, Lasso, Knife, Path Eraser, Measure, Reflect, Shear, Hand, Zoom and Rotate View keep no settings of their own and show nothing here; Free Transform's modes are in its widget on the canvas.

All of it belongs to the bar's Tool Options group, so hiding that group hides it. A bar short of room keeps the main fields of a selected shape (corner radii, points or sides and ratio, a spiral's segments, a 3D box's angles) until Opacity has left, and leaves them out before the Align buttons, X, Y, W and H. Its other fields leave before anything else, the last one first. A tool's settings leave after Select Similar, Smart Guides and Snapping.
