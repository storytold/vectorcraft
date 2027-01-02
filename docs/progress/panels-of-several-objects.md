# Panels show a mixed state while the selected objects differ

A setting in a panel or in the Control bar covers every selected object that it edits. While these objects differ in it, a
number field is blank, a drop-down reads Mixed, a check box shows a dash, and no button of a group is highlighted. A value set
there goes to each of the objects in one undo step. Leaving a blank field blank, or clearing what was typed into it, changes
nothing. Before, most of the settings below showed the values of the first selected object.

- **Live shapes:** The Corner drop-downs of rectangles and polygons in the Transform and Properties panels compare the corners
  that they set, also those for the single corners of rectangles. Make Sides Equal is enabled while any selected polygon has
  sides of different lengths.
- **Opacity:** The Opacity fields of the Properties panel and the Control bar compare the selected objects, as the field of the
  Transparency panel does. The field in the Control bar also shows the opacity of a targeted layer and of picked mesh points.
- **Transparency panel:** Isolate Blending, Opacity & Mask Define Knockout Shape, Clip and Invert Mask compare the selected
  objects. Clip and Invert Mask are enabled while any selected object has an opacity mask and no Appearance row is active. With
  several type paths selected, Opacity and Blend Mode compare the active Appearance row of each.
- **Stroke:** The arrowheads at both ends, their alignment and the width profile compare the selected strokes. The width profile
  does so in the Stroke panel, the Properties panel and the Control bar. Scale, Align and Swap are enabled while any selected
  stroke has an arrowhead, also when the first selected object has no stroke. Scale and Align then show no value, and the menu
  of an end where another stroke has an arrowhead reads Mixed. Flip Along and Flip Across are enabled while any of them has a
  width profile. A profile on a stroke with a scatter or bristle brush does not count, because these brushes do not use it. Add
  to Profiles and Delete Profile are disabled while the profiles differ.
- **Blend panel:** Every option compares the selected blends. Type and Ramp are enabled while any selected blend has steps that
  follow its spine, and disabled while a blend made without a spine is selected.
- **Envelopes in the Control bar:** The style, the orientation, the bend and the distortions of warps, or the rows and columns
  of meshes, compare the selected envelopes. They show for an envelope anywhere in the selection. Rows and Columns show only
  while every selected envelope is a mesh. While the contents of only some of the envelopes are edited, neither Edit Envelope nor
  Edit Contents is highlighted, and either of them goes to every selected envelope.
- **Escape in the Stroke panel:** Escape in an arrowhead scale or in a dash field puts back only the part that was typed. The
  other scale, and the other dashes and gaps, keep what a command set meanwhile.
- **Undo of a batch:** A batch also leaves no undo step, and keeps the steps to redo, when a command that records no step takes
  back what its only step did. When such a batch goes on with an edit in an undo group that it leaves open, canceling the group
  brings back the steps to redo.

Tests: `crates/ui-egui/src/panels/stroke.rs`, `crates/ui-egui/src/panels/tests_stroke.rs`,
`crates/engine-tests-session/src/tests/unchanged_edits.rs`, `crates/ui-egui-tests-panels/src/panels/transform/shape/tests.rs`,
`crates/ui-egui-tests-panels/src/panels/properties/tests.rs`, `crates/ui-egui-tests-panels/src/panels/transparency.rs`,
`crates/ui-egui-tests-panels/src/panels/tests_stroke.rs`, `crates/ui-egui-tests-panels/src/panels/tests_blend.rs`,
`crates/ui-egui/src/panels/tests_strokedepth.rs`, `crates/ui-egui-tests-canvas/src/chrome/tests.rs`,
`crates/engine-tests-paint/src/tests/opacitymask.rs`, `crates/engine-tests-paint/src/tests/strokeux.rs` and
`crates/engine-tests-draw/src/cmd/graph/tests.rs`.
