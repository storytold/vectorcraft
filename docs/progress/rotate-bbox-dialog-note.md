# Rotate Bounding Box dialog note

## Summary
- Added a muted note to **Object › Transform › Rotate Bounding Box…** (`object.rotateBoundingBox`) via `ParamDialog::footer_note` on the shared `HostedParamDialog`:
  *"To rotate the bounding box interactively, start rotating with the Rotate tool and press B while holding the mouse button."*
  - `ButtonPlace::Side` in pinned `craft-libs` `96cff4a` caused the `OK` button (`252..672, 232..260`) to overlap the `Angle` field (`540..613, 231..257`), so `.footer_note` alone is used to preserve the shared dialog layout and behavior (Alt→Reset / `ui.dialogReset`, automation keys, refusal clearing, and extra params such as `absolute`).
- Gave `object.rotateBoundingBox`'s `angle` row 3 decimals in `row()` (`crates/ui-egui/src/dialogs/command.rs`) so fractional angles like `22.5` are kept even when the dialog opens with a whole number (`0`).
- Added `dialogs::command::tests::rotate_bounding_box_shows_note_resets_and_accepts_fraction` in `crates/ui-egui-tests-dialogs/src/dialogs/command.rs`.

## Verification
- `cargo fmt -p vectorcraft-ui-egui -p vectorcraft-ui-egui-tests-dialogs -- --check`
- `cargo clippy -p vectorcraft-ui-egui --lib -- -D warnings`
- `cargo test -p vectorcraft-ui-egui-tests-dialogs --lib dialogs::command::tests::rotate_bounding_box_shows_note_resets_and_accepts_fraction`
