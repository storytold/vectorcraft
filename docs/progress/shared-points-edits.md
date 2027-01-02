# Shared Points edits

With the Shared Points tool, Alt-click adds anchors to shared edges, and Cmd/Ctrl-click deletes coincident anchors (#16080). Each key shows its own pointer. Both start with the same path hit as a plain click. Once a path is hit, eligible anchors and edges behind fills can take part. Cmd/Ctrl+Alt-click deletes the pressed edge and matching edges with the same ends. Partial overlaps stay.

Straight edges that overlap in part can be selected and moved together. Shared direction handles move together, including the twins of other picked handles. Paths locked or hidden mid-drag are left out of the preview and journal. After Space translates shared anchors, snapping uses their new positions. With Arrow Keys Move Selected Handles on, an arrow key moves the same handles as a drag. A handle whose anchor a clipping mask hides stays, unless its shape is selected. Alt pressed during a drag of whole shapes by one of their points or edges can still copy them; a drag from a fill makes no copy. An anchor added to an edge whose handles differ a little between the shapes puts the edge of the others on the pressed one (`matchCurve`), so the new points are at one place.

`select.sharedPoints` selects nearby shared anchors or edges. Add mode keeps whole paths selected whole. Shared handle and anchor insertion commands validate the primary handle side and segment position. A failed proportional handle edit leaves the document, selection, and history intact.

Regression coverage is in `crates/engine/tests/it/shared_points.rs` for partial edge deletion, visible guides, handle drags and nudges, clipping masks, Space snapping, additive selection, invalid inputs, and proportional rollback.
