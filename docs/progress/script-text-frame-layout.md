# The layout of a text frame in scripts

A script reads and sets a text frame's layout: `rowCount`, `columnCount`, `rowGutter` and `columnGutter` of area type, `startTValue` and `endTValue` of type on a path (which `pathText` takes too), `anchor` of point type, `opticalAlignment` and `antialias`; and it reads its `matrix`, as the help page https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/ lists them (`docs/mcp.md`). A T value is a path segment's number plus the curve's parameter in it, VectorCraft's own rule. `crates/engine-tests-session/src/tests/script_text_layout.rs`.
