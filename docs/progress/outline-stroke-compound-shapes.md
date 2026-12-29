# Outline Stroke and Expand of a compound shape with a stroke

Object › Path › Outline Stroke, and Object › Expand with its Stroke option on, turn a compound shape with a visible stroke into the path of its area with its fills, and the filled outline of its stroke. The art looks as before. They used to outline the strokes that its members keep, which don't paint: the shape got larger by half the stroke weight on each side and kept its own stroke.

This holds in each shape mode, for strokes inside, centered and outside, for joins and dashes, for the shape's own geometry and Pathfinder effects, and with a compound shape in another. Outlining leaves a compound shape without such a stroke as it is, whatever strokes its members keep. Expand's other options can still change its members, such as live shapes. The result is plain art and no longer a compound shape, as with Expand Compound Shape.

A member that is selected on its own is still outlined in the shape, as for a line that has to add an area.

Tests: `crates/engine-tests-draw/src/tests/compound_shape.rs`.
