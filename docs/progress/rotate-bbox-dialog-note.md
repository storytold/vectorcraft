# Rotate Bounding Box dialog note

## Summary
- Added a muted caption note directly below the OK and Cancel buttons in **Object › Transform › Rotate Bounding Box…** (`object.rotateBoundingBox`):
  *"To rotate the bounding box interactively, start rotating with the Rotate tool and press B while holding the mouse button."*
- Replaced the `ParamDialog::footer_note` path (which places text beside the buttons) with a small `RotateBoundingBoxDialog` in `crates/ui-egui/src/dialogs/command.rs` using `Dialog` + a vertical `Stack` footer (`FooterBar::buttons` above the caption `Text`).
- Preserved `confirm`/`cancel` handling, `drafts_parse` gating on OK, automation (`json_fields`, `set_json_field`, `confirm`), and switched `Angle:` to `commit_decimals(3)` so fractional angles are not rounded to integers.

## Verification
- `cargo fmt -p vectorcraft-ui-egui -- --check` passed.
- `cargo clippy -p vectorcraft-ui-egui --lib -- -D warnings` passed.
- `cargo build -p vectorcraft` passed and manual inspection confirmed the note renders under the buttons.
