# Interaction checklist reconciliation

The interaction checklist now reflects existing node-editing cursor glyphs, Live Paint Bucket swatch previews, Curvature editing, Selection intersection snapping and canvas-edge scrolling. The detailed Simplify row already covered its advanced options and direct-selected runs; two shorter duplicate rows, including a contradictory partial row, are removed.

Existing engine and tool regressions cover Curvature construction and editing, temporary selection-tool lending, Selection moves held by anchors or edges, and Live Paint cursor previews. The two Simplify interaction tests and six canvas-edge scrolling tests passed with those implementations unchanged.

Numeric-field interaction, contextual Properties actions, detached-window cursor delivery and the complete modifier fidelity pass remain separate work. Cursor display checks cover one macOS root window at one display scale. Parity scores, historical headers and headless reach are unchanged.
