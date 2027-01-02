# Dialogs, panel menus and Quick Actions cover all the selected objects

Envelope Options, Reset with Warp, Reset with Mesh, Blend Options, the Transparency menu, the Brushes panel, the Expand Shape
Quick Action and the Stroke panel go by every selected object that their commands edit. Before, they went by the first one.

- **Envelope dialogs:** A field in which the selected envelopes differ opens without a value. OK sends only the fields that
  have one, so each envelope keeps its own value for the others. Envelope Options, Reset with Warp and Reset with Mesh record no
  undo step when no envelope changes. Reset with Mesh with Maintain Envelope Shape leaves a mesh as it is when the number of
  rows and columns stays the same.
- **Blend Options:** The spacing, its count and the orientation open without a value where the selected blends differ. While the
  spacing is mixed, neither count shows. A mode picked there without a count leaves each blend in that mode its own count.
- **Transparency:** Release, Disable and Unlink Opacity Mask are enabled while any selected object has a mask, and the panel's
  button reads Release then. The menu shows Enable once every selected mask is disabled and Link once every one is unlinked. Make
  Opacity Mask is disabled for one object that has a mask, and for two objects when the lower one has a mask. Three or more
  objects can all have masks, because the ones below the topmost go into a group that takes the new mask.
- **Brushes:** The panel highlights the brush that the top strokes of all the selected objects draw with. It highlights none when
  they differ, and the current brush when none of them draws with a brush. Brush Options, Duplicate Brush and Delete Brush act on
  the highlighted brush, also when it was picked with a Cmd/Ctrl-click or a secondary click.
- **Quick Actions:** Expand Shape is offered while any selected object is a live shape.
- **Graph design art:** The Stroke and Transparency panels leave out the art of a graph design in a graph series, as their
  commands do, unless nothing else is selected. An active Appearance row of that art then does not count either. The picked
  points of a gradient mesh that is selected with such art show their opacity. The Fill and Stroke proxies count the art.

Tests: `crates/ui-egui/src/dialogs/envelope.rs`, `crates/ui-egui-tests-dialogs/src/dialogs/blend_options.rs`,
`crates/ui-egui/src/panels/transparency.rs`, `crates/ui-egui/src/panels/brushes/tests.rs`,
`crates/ui-egui/src/panels/properties/quick_actions/tests.rs`, `crates/engine-tests-paint/src/tests/envelope.rs`,
`crates/engine-tests-paint/src/tests/envelope_edit.rs`, `crates/engine-tests-paint/src/tests/opacitymask.rs` and
`crates/engine-tests-draw/src/cmd/graph/tests.rs`.
