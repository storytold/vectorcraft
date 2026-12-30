Adds the live, non-destructive **Vector Bevel** effect (`stylize.vectorBevel`) under **Effect › Stylize › Vector Bevel…** (#15117).

- 15 built-in bevel profiles: Flat, Rounded, Rounded 2, Chiseled, Chiseled 2, Round Frame, Round Frame 2, Flat Top Frame, Point Frame 1–3, Ruffle Frame 1–4.
- Supports `inside`/`outside` direction, `miter`/`round`/`bevel` corner joins, bevel `size`, `depth`, directional lighting (`lightAngle`, `lightElevation`), `contrast`, `highlight`, and smoothness `steps`.
- Pure 2D top-down vector output (clipped offset bands + flat cap) that expands cleanly to editable vector paths via **Expand Appearance**.
- On a group or layer, Pathfinder effects listed before the bevel combine the members first, and so do the shape modes of a compound shape. The members of a clip group stay apart, and so do those of a clipping layer whose Pathfinder effect leaves its members as they are. The group's own fills get facets, and its own strokes are drawn as strokes.
- Tests: `crates/effects/src/vector_bevel.rs`.
