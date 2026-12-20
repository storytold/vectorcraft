# Width points across the start of a closed path

On a closed path that starts at a smooth anchor, the first width point also places one at the stroke's weight half a turn away. The width runs on smoothly across the path's start instead of returning to the stroke's weight there, and a width point dragged out at the start has a handle of its own. Later edits, moves, copies and deletions keep the width smooth at the start. Adjust Adjoining Width Points takes the nearest points round the path, past the start.

Adding a width point to a closed path that starts at a corner, an open path, a built-in profile, or a stroke whose ends were set before does not automatically smooth the seam. A profile whose ends already lie on the closed curve through its other points is read as smooth on any path, but editing one with the same width at every point keeps its ends as they are on a path that starts at a corner. These rules are VectorCraft's own.
