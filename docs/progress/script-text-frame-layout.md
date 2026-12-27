# The layout of a text frame in scripts

A script reads and sets a text frame's layout: `rowCount`, `columnCount`, `rowGutter` and `columnGutter` of area type, `startTValue` and `endTValue` of type on a path (which `pathText` takes too), `anchor` of point type, `opticalAlignment` and `antialias`; and it reads its `matrix`, as the help page https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/ lists them (`docs/mcp.md`). A T value is a path segment's number plus the curve's parameter in it, VectorCraft's own rule. `textPath` is in [its own note](script-text-path.md). `crates/engine-tests-session/src/tests/script_text_layout.rs`.

A text frame's `flowLinksHorizontally` reads and sets the Text Flow of area type, by rows or by columns, and its `spacing` the Spacing of Type on a Path Options, two members the same help page lists (`docs/mcp.md`). The range of `spacing` and the errors are VectorCraft's own rules. `crates/engine-tests-session/src/tests/script_text_layout.rs`.
