# Plug-in document content events (#2188, item 20452)

Source implementation adds the additive `document.changed` generic event and
`document` panel subscription at the existing API level. The detector uses
`DocState::same_content` and the existing bounded delivery queue. Panel
refreshes keep independent content and selection baselines and share the
existing quarter-second budget. Automatic document answers cannot run commands.

Behavioral coverage uses repository-generated synthetic WAT fixtures and
controlled egui time. Tests cover settled artwork and resource edits, undo and
redo, canceled and committed previews, non-content changes, refresh scheduling,
document switches and command refusal.

Verification pending on the build host. No tests or builds ran in this
source-only worktree. Baseline acceptance, detector and read-only guard
counterfactuals, exact red/green runs and peer merge-tree verification remain
pending.
