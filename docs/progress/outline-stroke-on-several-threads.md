# Outline Stroke works on several threads

Object → Path → Outline Stroke, and the Stroke option of Object → Expand, work out the outlines of a selection on up to
eight threads, limited by the number of processors. The art, its order, its IDs, the warnings and the errors are the same
as on one thread, and the command is still one undo step.

- A very complex stroke is outlined in pieces on several threads. It shares the processors with the other strokes, and
  uses the ones that become free when no strokes are left for the other threads. Its pieces can use all processors, also
  more than eight.
- The outlines of one run stay in memory until the command has used them. A selection whose outlines take more than 64 MB
  is outlined in parts, a few objects at a time.
- In the browser, in a document that draws plug-in effects, and for a single object, the command works on one thread.
- Compound shapes are outlined one after another. So are objects that have a stroke with a brush, a stroke with a
  gradient along or across it, or an effect that changes their geometry.
- Strokes that may stay in place because of a 3D effect are skipped when outlines are made ahead.
- Selections with fewer than 256 anchors in the paths to outline skip making stroke areas ahead.
