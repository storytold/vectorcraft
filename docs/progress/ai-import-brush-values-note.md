# Notes for Calligraphic, Scatter and Bristle brushes that open without some settings

A `.ai` or EPS whose editing data has a Calligraphic, Scatter or Bristle brush with settings VectorCraft can't read opens with a note for each kind that counts such brushes. The notes cover unknown variation codes, out-of-range values that are clamped, unknown numbers or fields, and Calligraphic pairs with a low value above the high value. Unread Scatter colorization is counted in a separate note.

A Calligraphic brush's angle and each value of a Fixed Scatter rotation outside -180° to 180° are always turned by whole turns into that range. A varying Scatter rotation is turned as a whole when both values are within ±1,000,000° and the same shift by whole turns brings both into range. Otherwise, out-of-range values are moved to the ends and the brush is counted in the note.

A Bristle brush opens with its tip shape (Round Point, Flat Fan and the others) in the Brushes panel. Before, every one opened as Round Point. One whose shape has another name opens as Round Point and is counted in the note. Tests: `crates/eps-read/src/import/ai/tests.rs`.
