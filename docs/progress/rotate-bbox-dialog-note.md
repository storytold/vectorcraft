# Rotate Bounding Box dialog note

## Summary
- Added a muted caption note on its own row under the `Angle` field and above the `OK`/`Cancel` buttons in **Object › Transform › Rotate Bounding Box…** (`object.rotateBoundingBox`) via `ParamDialog::below` on the shared `HostedParamDialog`:
  *"To rotate the bounding box interactively, start rotating with the Rotate tool and press B while holding the mouse button."*
  - Preserves all shared dialog behavior (Alt→Reset / `ui.dialogReset`, automation keys, refusal clearing, and extra params such as `absolute`), while avoiding the `ButtonPlace::Side` overlap in pinned `craft-libs` `96cff4a` and keeping the note off the button row.
- Gave `object.rotateBoundingBox`'s `angle` row 3 decimals in `row()` (`crates/ui-egui/src/dialogs/command.rs`) so the field shows fractional angles like `22.5` instead of rounding the displayed value to a whole number when the dialog opens with `0`.
- Added `dialogs::command::tests::rotate_bounding_box_shows_note_resets_and_accepts_fraction` in `crates/ui-egui-tests-dialogs/src/dialogs/command.rs`.

## Verification
- `cargo fmt -p vectorcraft-ui-egui -p vectorcraft-ui-egui-tests-dialogs -- --check`
- `cargo clippy -p vectorcraft-ui-egui --lib -- -D warnings`
- `cargo test -p vectorcraft-ui-egui-tests-dialogs --lib dialogs::command::tests::rotate_bounding_box_shows_note_resets_and_accepts_fraction`
- `cargo build -p vectorcraft`
