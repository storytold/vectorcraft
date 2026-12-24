# Importer nested layers

API 4 importer output with the existing layer kind accepts ordered mixed children of artwork indexes and
sublayers. Legacy flat object lists keep their increasing index order. The decoder checks exclusive
fields, global object ownership, aggregate layer count and layer depth. The engine assembles native
layers in the supplied order with their visibility and locking and checks the actual document depth,
including compound-path members, before returning the document for Open or Place.

Synthetic unit fixtures cover mixed order, malformed children, ownership and layer limits. Existing
WAT integration test binaries cover native hierarchy and IDs, native save/reopen, atomic refusal
including excessive compound depth, and visible nested placement with undo/redo.

Linux build-host validation passed: 315 plug-in tests and 14,729 engine library/import/place tests,
with 14 skipped. All five new cases passed. Unchanged-main replay rejected the new hierarchy
while the existing flat controls passed; removing only the actual-tree depth guard made the
depth regression fail. Strict Clippy with warnings denied, workspace test compilation,
formatting, test-lint and the brand, layer, asset, shard and UI-command checks passed.
No native application or cross-platform checks were run.
