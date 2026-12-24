# Plug-in document content events (#2188, item 20452)

The additive `document.changed` generic event and `document` panel subscription
use the existing API level and bounded dispatcher. Content detection uses
`DocState::same_content`. Panel refreshes retain independent content and selection
baselines and share the existing quarter-second budget. Automatic document
answers cannot run commands.

Repository-generated WAT fixtures and controlled egui time cover settled artwork
and resource edits, undo and redo, canceled and committed previews, non-content
changes, refresh scheduling, document switches and command refusal. Separate
counterfactuals demonstrate missing delivery, coalescing, read-only enforcement
and subscription admission before checking the implemented behavior.

On the Linux build host, all 313 plug-in package tests and 23,776 engine/UI library
tests passed. The latter run reported 17 skipped tests and one leaky PSD-reading
case counted as passed. Native application and platform accessibility checks were
not run. Document lifecycle and theme notifications remain separate work.

Strict Clippy with warnings denied, workspace test compilation, formatting and
the repository test-lint, brand, layer, asset, shard and UI-command checks passed
on the build host. No builds or tests ran in the source worktree.
