//! The row of a plug-in's `file` parameter: the names of the files a person chose for the run, a button that asks for
//! them, and Clear. The app answers the buttons, whose requests start with [`CHOOSE`] and [`CLEAR`].

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Elide, Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};

use crate::i18n::fmt;

/// The request of a row's Choose button, followed by the row's key.
pub const CHOOSE: &str = "files.choose:";
/// The request of a row's Clear button, followed by the row's key.
pub const CLEAR: &str = "files.clear:";

/// The field, followed by a row's key, that says why the files last chosen for the row were refused.
pub const REFUSED: &str = "__files:";

/// Most file names a row lists.
const LISTED: usize = 5;

/// The row of file parameter `key`, which holds several files or one.
pub(crate) fn row(key: &str, name: Label, several: bool) -> Param {
    let owned = key.to_owned();
    Param::custom(key, name, move |ui, fields, cx| {
        let names = listed(fields.get(&owned));
        let refused = fields.text(&format!("{REFUSED}{owned}")).map(str::to_owned);
        let mut pressed = None;
        let shown = Stack::new().show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                let choose = if several { tl!("Choose Files…") } else { tl!("Choose File…") };
                if Button::new(choose).id_salt((CHOOSE, owned.as_str())).show(ui).clicks > 0 {
                    pressed = Some(CHOOSE);
                }
                if !names.is_empty() && Button::new(tl!("Clear")).id_salt((CLEAR, owned.as_str())).show(ui).clicks > 0 {
                    pressed = Some(CLEAR);
                }
            });
            for name in names.iter().take(LISTED) {
                Text::new(name.clone()).elide(Elide::Middle).show(ui);
            }
            if let Some(more) = names.len().checked_sub(LISTED).filter(|more| *more > 0) {
                Text::new(fmt(tl!("and {n} more"), &[("n", &more.to_string())])).shade(Shade::Muted).show(ui);
            }
            if let Some(why) = &refused {
                Notice::new(Tone::Bad, why.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
        });
        if let Some(action) = pressed {
            cx.request_action(format!("{action}{owned}"));
        }
        shown.output
    })
    .opens_with(FieldValue::Json(json!([])))
    .on_set(set_from_outside)
}

/// The names a row's value lists.
fn listed(value: Option<&FieldValue>) -> Vec<String> {
    match value {
        Some(FieldValue::Json(Value::Array(names))) => names.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// A value set from outside the row (`ui.dialog.set`): only the empty list, which clears the row.
fn set_from_outside(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if value.as_array().is_none_or(|names| !names.is_empty()) {
        return Err(format!("`{key}`: a person chooses its files in the dialog; only [] can be set, which clears them"));
    }
    fields.set(key, FieldValue::Json(value));
    Ok(())
}
