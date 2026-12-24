Preferences > Selection & Anchor Display has Select Newly Drawn Objects, on by default. Off, the shape, line, arc, spiral, grid, flare, circle, freehand, connector, pen, curvature and type tools leave the prior selection in place once the new art is finished. Undo and Redo keep the prior selection for art drawn in one step. A Pen or Curvature path is selected when Undo or Redo returns to an earlier drawing step. Quick Pen, Smart Pen, Parametric Shape, 3D Box and the graph tools still select what they draw.

An explicit pick keeps a drawing preview selected on release, and an explicit endpoint pick keeps a new Pen path selected when drawing ends. Playback restores anchor picks on targeted objects and skips a departing tool's restoration when all saved objects are ineligible. Batch parameter preflight includes the shapes in a trail. Deselect clears Curvature Circle exclusions during a temporary Selection gesture.

Finishing type editing keeps an explicitly selected type path. Playback deselects a path if a restored segment has different endpoint indices or its subpath has a different anchor count.

Undo and Redo preserve whether the Pen selected an endpoint automatically. Finishing a Pen close keeps picks made on the live close preview. A blank Cmd-click (Ctrl-click on Windows and Linux) makes earlier Curvature Circles reachable again.
