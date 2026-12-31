//! What panels drag onto art and onto each other.

use serde_json::json;
pub(crate) use vectorcraft_ui_dialogs::panel_drag::{DraggedPattern, unlinked_params};
pub use vectorcraft_ui_dialogs::panel_drag::{PanelDrag, SwatchRows};

use crate::VectorcraftApp;

/// Finds `pattern` in the active document, or adds it there with its swatch (`pattern.addFromDocument`), and runs
/// `apply` with its name and its swatch's name in that document, as one undo step. When either fails, neither changes
/// the document. A pattern of contents File › Revert replaced applies nothing.
pub(crate) fn run_with_pattern(
    app: &mut VectorcraftApp,
    pattern: &DraggedPattern,
    apply: impl FnOnce(&mut VectorcraftApp, &str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let stale = |reverts| app.session.documents().iter().any(|d| d.uid == pattern.document && d.reverts != reverts);
    if pattern.reverts.is_some_and(stale) {
        return Ok(());
    }
    // Typing in progress is its own undo step, which a refused drop keeps.
    crate::panels::character::try_end_typing(app)?;
    let scope = app.session.begin_undo_scope();
    let key = if pattern.swatch { "swatch" } else { "name" };
    let added = app.run("pattern.addFromDocument", json!({"sourceDocument": pattern.document, key: pattern.name}));
    let result = added.and_then(|v| match (v["name"].as_str(), v["swatch"].as_str()) {
        (Some(name), Some(swatch)) => apply(app, name, swatch),
        _ => Err("the pattern couldn't be added".into()),
    });
    if let Some(scope) = scope {
        app.session.end_undo_scope(scope, result.is_err());
    }
    result
}
