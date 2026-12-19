# Font file preflight

Use Type › Preflight Font File to check a saved TTF, OTF, WOFF or WOFF2 font before sharing it. The report shows the detected format, table and glyph counts, names, nominal Unicode coverage, units per em and layout feature tags for a structurally valid file. When a file has a structural problem, the report describes the first part that needs attention. This is a read-only check and can run without an open drawing. The same button in Create Font compares a chosen binary with the names, coverage, horizontal advances and layout feature tags that the current drawing and draft settings would export. The report identifies differences and incomplete inspection.

`text.preflightFont` provides the same result for automation. Pass an allowed `path` or `dataBase64` and an optional `name`. `compareDrawing: true` uses the drawing's saved font settings, or supply a draft settings object.
