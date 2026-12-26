# Select Behind inside a turned blend key

Select Behind now measures painted and geometric bounds in the drawn frame when
an isolated blend key turns its children. The admission check reaches the drawn
artwork before cycling through its overlapping objects. Ordinary objects keep
the existing preview-aware bounds measurement.

The regression uses two original overlapping rectangle paths: its pointer lies
inside their drawn frame and outside their stored bounds. It checks the back
object hit and the Select Behind admission together.
