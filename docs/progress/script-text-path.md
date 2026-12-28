# The path of a text frame in scripts

A text frame's `textPath` gives the path of area type or type on a path as a `TextPath` (https://ai-scripting.docsforadobe.dev/jsobjref/TextPath/), whose points, position, size, fill, stroke and overprint read and set, and whose points select together through `PathPoint.selected` (`docs/mcp.md`). A path that opens keeps the start of its text: a start at the end of the closed path is the start of the open one. `crates/engine-tests-session/src/tests/script_text_path.rs`.
