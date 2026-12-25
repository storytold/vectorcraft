Adds the live, non-destructive **Vector Bevel** effect (`stylize.vectorBevel`) under **Effect › Stylize › Vector Bevel…** (#15117).

- 15 built-in bevel profiles: Flat, Rounded, Rounded 2, Chiselled, Chiselled 2, Round Frame, Round Frame 2, Flat Top Frame, Point Frame 1–3, Ruffle Frame 1–4.
- Supports `inside`/`outside` direction, `miter`/`round`/`bevel` corner joins, bevel `size`, `depth`, directional lighting (`lightAngle`, `lightElevation`), `contrast`, `highlight`, and smoothness `steps`.
- Pure 2D top-down vector output (clipped offset bands + flat cap) that expands cleanly to editable vector paths via **Expand Appearance**.
- Tests: `crates/effects/src/vector_bevel.rs`.
