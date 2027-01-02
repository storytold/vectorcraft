A command that took a number past its only limit moved it to the limit and reported success. The params below now give an
error that names the param and its limit, and nothing changes:

- `rays` and `rings` of a flare, `radius` of `shape.rectangle`, `tol` of `path.reshape`, `tolerance` of the gradient mesh commands, `reference` and `seed` of `object.transformEach`, the sizes of `object.createTrimMarks`, the spacings of `object.createObjectMosaic`, `width` and `height` of `graph.create`, and `leading` and `strokeWidth` of the text style commands.
- A saved step with such a number still plays with the nearest limit. A saved `graph.create` with a negative `width` or `height` uses its length, at least 1 pt.

The gradient mesh commands that take a `tolerance` are named in [the tolerance of gradient mesh commands](gradient-mesh-command-tolerance.md).

The `clamped-param` rule of the test lint also reports `max` and `min` on a param. It follows a param that a closure or a block
gives as a fallback, and it stops where a closure gives another number.

Tests: `crates/engine-tests-session/src/tests/params.rs` and `xtask/src/test_lint/clamped_param.rs`. Headline numbers unchanged.
