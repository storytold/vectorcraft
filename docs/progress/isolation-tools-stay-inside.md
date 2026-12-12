In isolation mode, except for the Shaper source edits described below, tools that look for art under the pointer change only the art in the isolated object: the Eraser, Knife, Blob Brush, Join, Liquify, Symbolism, Shaper, Width, Mesh, Live Paint Bucket and Corner tools, and the Extend Path, Slide Anchor and Shared Edge tools. Regression tests: `crates/engine/src/tests/isolation_scope.rs`.

Scribbles in Construction mode or with an original source isolated replace the enclosing Shaper Group and leave isolation. Clicks in Construction mode select originals. Shaper refuses isolated compound members; isolate the whole compound before scribbling. Width cannot change a shared stroke outside isolation. A cut that splits the isolated root ends that root’s isolation, keeping all selected pieces editable.

Canceling edits restores isolation ended by a cut or deletion unless a later explicit isolation choice superseded it. This includes choosing another object and explicitly leaving isolation.
