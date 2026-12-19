# Width points across the start of a closed path

On a closed path that starts at a smooth anchor, the first width point also places one at the stroke's weight half a turn away. The width runs on smoothly across the path's start instead of returning to the stroke's weight there, and a width point dragged out at the start has a handle of its own. Later edits, moves, copies and deletions keep the width smooth at the start. Adjust Adjoining Width Points takes the nearest points round the path, past the start.

Closed paths that start at a corner, open paths, profiles from the Profile list, and strokes whose ends were set before keep their widths at the start. These rules are VectorCraft's own.
