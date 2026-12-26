# AI and EPS import of a line shared by several text objects

The page can draw two numbers on either side of a mark as a single string. Even when both editable objects survived import, the importer reported missing type and blocked overwriting the file with `convert`.

The measured comparison now checks remaining words in reading order at their drawn positions. It accounts for each piece separately and uses the visible text of threaded frames. All Caps and named ligatures can match their displayed forms. Private-use characters must match exactly and be drawn by the same glyph of the same font on both sides.

Unresolved allocations, uncertain frame contents and words without a matching position retain the conservative loss check. This does not reconstruct missing text objects.

The native import tests cover single lines, case, ligatures and mismatched positions. The multi-piece regression checks that partial coverage still reports missing type and full coverage clears it. A two-font regression checks that the same private-use character in another font keeps the loss note.
