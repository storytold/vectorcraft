# Notes for Calligraphic, Scatter and Bristle brushes that open without some settings

A `.ai` or EPS whose editing data has a Calligraphic, Scatter or Bristle brush with settings VectorCraft can't read opens with a note for each kind that counts such brushes. The notes cover a code for how a value varies that isn't known, a value outside the range of its option, and a number or a field that isn't known. A Scatter brush that loses only its colorization is counted in the note for colorizations.

A Scatter brush's rotation and a Calligraphic brush's angle can be turned by whole turns to fit within -180° to 180°, so a rotation of 360° opens as 0°. When no whole turns put a range within those limits, its out-of-range values are moved to the ends and the brush is counted in the note.

A Bristle brush opens with its tip shape (Round Point, Flat Fan and the others) in the Brushes panel. Before, every one opened as Round Point. One whose shape has another name opens as Round Point and is counted in the note. Tests: `crates/eps-read/src/import/ai/tests.rs`.
