# Interaction checklist reconciliation

The interaction checklist now reflects existing node-editing cursor glyphs, Live Paint Bucket swatch previews, Curvature editing, Selection intersection snapping and canvas-edge scrolling. The detailed Simplify row already covered its advanced options and direct-selected runs; two shorter duplicate rows, including a contradictory partial row, are removed.

Existing engine and tool regressions cover Curvature construction and editing, temporary selection-tool lending, Selection moves held by anchors or edges, and Live Paint cursor previews. `simplify_slider_and_dialog_simplify_only_the_direct_selected_part_of_a_path` and `simplify_and_smooth_follow_the_selections_paths` cover Simplify of part of a path and when the canvas context menu lists it. `canvas::tests_edge_scroll` covers canvas-edge scrolling, the Hand and freehand tools that do not scroll, and the Zoom tool's clicks and marquee.

Numeric-field interaction, contextual Properties actions, detached-window cursor delivery and the complete modifier fidelity pass remain separate work. Cursor display checks cover one macOS root window at one display scale. Scores, historical headers and headless reach are unchanged.
