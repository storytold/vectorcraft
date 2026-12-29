# Outline Stroke and Expand of a compound shape with a stroke

Object › Path › Outline Stroke, and Object › Expand with its Stroke option on, turn a compound shape with a visible stroke into the path of its area with its fills, and the filled outline of its stroke. The art looks as before. They used to outline the strokes that its members keep, which don't paint: the shape got larger by half the stroke weight on each side and kept its own stroke.

This holds in each shape mode, for strokes inside, centered and outside, for joins and dashes, for the shape's own geometry and Pathfinder effects, and with a compound shape in another. Outlining leaves a compound shape without such a stroke as it is, whatever strokes its members keep. Expand's other options can still change its members, such as live shapes. The result is plain art and no longer a compound shape, as with Expand Compound Shape.

Expand's Fill option expands the shape's own gradient or pattern fill once Stroke has made the shape a path. `object.expand.info` says so in `strokeArt`, and the Expand dialog disables Fill while Stroke is off when only such a shape has a fill to expand. As before, the menu asks for Expand Appearance first for a compound shape with paint of its own. When an effect of a member or of the shape can't be applied in full, as with a missing plug-in, the command fails and nothing changes.

A member that is selected on its own is still outlined in the shape, as for a line that has to add an area.

Tests: `crates/engine-tests-draw/src/tests/compound_shape.rs`, `crates/engine-tests-paint/src/tests/expand_incomplete_effects.rs` and `crates/ui-egui/src/dialogs/expand.rs`.
