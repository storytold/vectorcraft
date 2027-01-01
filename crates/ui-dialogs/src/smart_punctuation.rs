//! Type › Smart Punctuation…: which keyboard characters to replace with their typographic forms,
//! where (the selected type or the whole document) and whether to report how many of each were
//! replaced. OK runs `type.smartPunctuation` as one undo step, and the dialog opens on the fields
//! confirmed last.
//!
//! Fields: the switches `fiLigatures`, `flLigatures`, `quotes`, `spaces`, `dashes`, `ellipsis` and
//! `fractions`, `scope` (`selection` or `document`) and `report`.

use std::collections::HashSet;

use craft::ui::contract::{Bind, SaveKey};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};

use crate::VectorcraftApp;

/// The command OK runs, the menu item's, and the key of the dialog on the host.
pub const COMMAND: &str = "type.smartPunctuation";

// PLAN: a SaveKey is `crate_prefix.name`, so the key carries the `vectorcraft` prefix.
const REMEMBER: SaveKey = SaveKey::new("vectorcraft.smartPunctuation");

/// The replacement options in the dialog's order: (field, the key of their count in the
/// command's reply, label).
fn options() -> [(&'static str, &'static str, &'static str); 7] {
    [
        ("fiLigatures", "fiLigatures", tl!("ff, fi, ffi Ligatures")),
        ("flLigatures", "flLigatures", tl!("ff, fl, ffl Ligatures")),
        ("quotes", "quotes", tl!("Smart Quotes")),
        ("spaces", "spaces", tl!("Smart Spaces")),
        ("dashes", "dashes", tl!("En, Em Dashes")),
        ("ellipsis", "ellipses", tl!("Ellipses")),
        ("fractions", "fractions", tl!("Expert Fractions")),
    ]
}

/// The command's parameters: the switches and the scope.
fn params_of(result: &ParamResult) -> Value {
    let mut p = serde_json::Map::new();
    for (key, ..) in options() {
        p.insert(key.into(), json!(result.fields.bool(key).unwrap_or(false)));
    }
    p.insert("scope".into(), json!(if result.fields.text("scope") == Some("document") { "document" } else { "selection" }));
    Value::Object(p)
}

/// Open Smart Punctuation on the fields confirmed last (quotes, dashes and ellipses on the first
/// time). With nothing selected the scope is the whole document. OK runs the command and, with
/// Report Results on, lists how many of each chosen replacement it made.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    let source = app.session().active().ok_or("no document")?;
    let document = (source.uid, source.reverts);
    let selected = !source.selection.is_empty();
    let selection = source.selection.objects.iter().copied().collect::<HashSet<_>>();
    let mut params: Vec<Param> = options()
        .into_iter()
        .map(|(key, _, label)| Param::new(key, label, ParamKind::bool(matches!(key, "quotes" | "dashes" | "ellipsis"))))
        .collect();
    let scope = ParamKind::radio(
        vec![("selection".to_owned(), Label::from(tl!("Selected Text Only"))), ("document".to_owned(), Label::from(tl!("Entire Document")))],
        Some("selection".to_owned()),
    );
    params.push(Param::new("scope", tl!("Replace In"), scope).disabled_options(if selected { vec![] } else { vec!["selection"] }));
    params.push(Param::new("report", tl!("Report Results"), ParamKind::bool(false)));
    let mut dialog = HostedParamDialog::new(&ctx, COMMAND, DialogFields::new(), move |fields| {
        ParamDialog::command(COMMAND, tl!("Smart Punctuation"), params.clone()).values(Bind::bound(fields)).remember(REMEMBER)
    });
    if !selected {
        dialog.set_field("scope", FieldValue::Text("document".into()));
    }
    let owner = egui::Id::unique((COMMAND, "opening-drawing"));
    ctx.data_mut(|data| data.insert_temp(owner, document));
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| -> Result<(), String> {
        let document = ctx.data(|data| data.get_temp::<(u64, u64)>(owner));
        let Some(active) = app.session().active().filter(|st| document.is_some_and(|(uid, _)| st.uid == uid)) else {
            return Err(tl_later!("Return to the original drawing to replace its punctuation").into());
        };
        if document.is_some_and(|(_, reverts)| active.reverts != reverts) {
            return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").into());
        }
        let params = params_of(result);
        if params["scope"] == "selection"
            && (active.selection.is_empty()
                || active.selection.objects.len() != selection.len()
                || active.selection.objects.iter().any(|id| !selection.contains(id)))
        {
            return Err(tl_later!("The selected text changed. Restore the selection to continue.").into());
        }
        let r = app.run(COMMAND, params)?;
        result.remember(&ctx);
        if result.fields.bool("report") == Some(true) {
            let lines: Vec<String> = options()
                .into_iter()
                .filter(|(key, ..)| result.fields.bool(key) == Some(true))
                .map(|(_, count, label)| format!("{} {}", crate::i18n::colon(label), r["replaced"][count].as_u64().unwrap_or(0)))
                .collect();
            app.tell(tl!("Smart Punctuation"), &lines.join("\n"));
        }
        Ok(())
    };
    super::host::open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}
