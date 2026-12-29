//! Web: Type › Added Fonts… ([`run`]) lists the font files the browser keeps from Type › Add Font
//! Files… ([`crate::kept_fonts`]), with Remove for the selected one and Remove All. A removed font
//! stays in use until the page reloads.
//!
//! Fields: `selected` (the `id` of a listed font, or null) and, read only, `fonts` (`[{id, name, size}]`,
//! `size` in bytes), `state` (`reading`, `ready` or `failed`) and `error` (why the list could not be read,
//! else null).

use std::borrow::Cow;

use craft::behavior::{DisplayOrder, ItemSource, Selection, SelectionChange};
use craft::ui::buttons::Button;
use craft::ui::contract::{
    Bind, CollectionEvent, Politeness, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, announce, clicked,
};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow};
use craft::ui::sections::{DialogRole, FooterButton};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::kept_fonts::{self, KeptFont};

/// The dialog's key and kind.
pub(crate) const KIND: &str = "addedFonts";

/// The UI command that opens it.
pub(crate) const COMMAND: &str = "type.addedFonts";

/// The rows the list shows before it scrolls.
const LIST_ROWS: u16 = 10;

/// What a button asked for, done by [`pump`] once the dialog is drawn.
enum Action {
    /// Remove the font with this digest.
    Remove(String),
    RemoveAll,
}

/// The kept fonts as list rows, keyed by position.
struct Names<'a>(&'a [KeptFont]);

impl DisplayOrder<usize> for Names<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> usize {
        at
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.0.get(at).map(|font| Cow::Borrowed(font.name.as_str()))
    }
}

impl ItemSource<usize> for Names<'_> {}

/// The kept fonts and the buttons that remove them.
#[derive(Default)]
pub(crate) struct AddedFonts {
    /// The latest list ([`kept_fonts::KeptFonts::fonts`]); `None` until the browser answers.
    fonts: Option<Result<Vec<KeptFont>, String>>,
    /// The digest of the selected font.
    selected: Option<String>,
    /// What a button asked for, taken by [`pump`].
    action: Option<Action>,
}

impl AddedFonts {
    fn listed(&self) -> &[KeptFont] {
        match &self.fonts {
            Some(Ok(fonts)) => fonts,
            _ => &[],
        }
    }

    /// The position of the selected font in the list.
    fn at(&self) -> Option<usize> {
        self.listed().iter().position(|font| Some(&font.digest) == self.selected.as_ref())
    }

    /// Takes the latest list. When the selected font is gone, the one in its place is selected.
    fn take_list(&mut self, fonts: Option<Result<Vec<KeptFont>, String>>) {
        let at = self.at();
        self.fonts = fonts;
        if self.at().is_none() {
            let listed = self.listed();
            self.selected = at.and_then(|at| listed.get(at).or(listed.last())).map(|font| font.digest.clone());
        }
    }
}

impl StackDialog for AddedFonts {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn json_fields(&self) -> Option<Value> {
        let fonts: Vec<Value> = self.listed().iter().map(|font| json!({"id": font.digest, "name": font.name, "size": font.size})).collect();
        let (state, error) = match &self.fonts {
            None => ("reading", None),
            Some(Ok(_)) => ("ready", None),
            Some(Err(e)) => ("failed", Some(e)),
        };
        Some(json!({"selected": self.selected, "fonts": fonts, "state": state, "error": error}))
    }

    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        match field {
            "selected" => {}
            "fonts" | "state" | "error" => return Err(FieldRefusal::ReadOnly.message(field)),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        let id = value.as_str().filter(|id| self.listed().iter().any(|font| font.digest == *id)).map(str::to_owned);
        if id.is_none() && !value.is_null() {
            return Err(FieldRefusal::Rejects(&value).message(field));
        }
        self.selected = id;
        ctx.request_repaint();
        Ok(())
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let at = self.at();
        let (mut picked, mut action) = (None, None);
        let dialog = Dialog::new(tl!("Added Fonts")).buttons([FooterButton::new(tl!("Close"), DialogRole::Cancel)]);
        let shown = dialog.show(ui, |ui, _| {
            Stack::new().show(ui, |ui, _| {
                Text::new(tl!("Font files you add are kept in this browser and are not sent anywhere.")).show(ui);
                match &self.fonts {
                    None => {
                        Text::new(tl!("Reading the fonts…")).shade(Shade::Muted).show(ui);
                    }
                    Some(Err(e)) => {
                        Text::new(crate::i18n::msg(e)).shade(Shade::Muted).show(ui);
                    }
                    Some(Ok(fonts)) if fonts.is_empty() => {
                        Text::new(tl!("No fonts are kept in this browser.")).shade(Shade::Muted).show(ui);
                    }
                    Some(Ok(fonts)) => {
                        let events = List::new(tl!("Added Fonts"))
                            .select(SelectMode::Single)
                            .max_rows(LIST_ROWS)
                            .selection(Bind::given(at.map_or_else(Selection::default, Selection::single)))
                            .show_items(ui, &Names(fonts), &mut |&k, _| {
                                ListRow::new(fonts[k].name.clone()).trailing(crate::panels::links::size_label(fonts[k].size as u64))
                            })
                            .events;
                        for event in events {
                            if let CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } = event {
                                picked = keys.last().and_then(|&k| fonts.get(k)).map(|font| font.digest.clone());
                            }
                        }
                        Row::new().show(ui, |ui, _| {
                            if clicked(&Button::new(tl!("Remove")).enabled(at.is_some()).show(ui)) {
                                action = self.selected.clone().map(Action::Remove);
                            }
                            if clicked(&Button::new(tl!("Remove All")).show(ui)) {
                                action = Some(Action::RemoveAll);
                            }
                        });
                        Text::new(tl!("A removed font stays in use until the page reloads.")).shade(Shade::Muted).show(ui);
                    }
                }
            });
        });
        if picked.is_some() {
            self.selected = picked;
        }
        if action.is_some() {
            self.action = action;
        }
        shown.output.result(|| ())
    }
}

/// Opens the dialog and returns null, or starts a removal and returns the pending status.
pub(crate) fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if !crate::io::is_web(app) {
        return Err(tl!("Added fonts are kept in the web app.").to_string());
    }
    if let Some(key) = p.as_object().and_then(|params| params.keys().find(|key| *key != "remove")) {
        return Err(format!("unknown parameter `{key}`; the command takes: remove"));
    }
    match p.get("remove") {
        None => return open(app),
        Some(_) if app.services.kept_fonts.is_none() => return Err(tl!("No fonts are kept in this browser.").to_string()),
        Some(Value::String(all)) if all == "all" => kept_fonts::remove_all(app),
        Some(Value::String(id)) if is_id(id) => kept_fonts::remove(app, id),
        Some(_) => return Err("`remove` takes the `id` of a font in the field `fonts` of the dialog `addedFonts`, or \"all\"".into()),
    }
    Ok(json!({ "background": true, "status": app.ui.status }))
}

/// Whether `id` has the form of a font's: a SHA-256 in lowercase hexadecimal.
fn is_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Opens the dialog and reads the list again.
fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let dialog = AddedFonts { fonts: current(app), ..Default::default() };
    app.dialogs().ok_or("no window")?.with(|host| host.open(dialog));
    kept_fonts::refresh(app);
    Ok(Value::Null)
}

/// The list as the dialog shows it. A web app without a store keeps no fonts.
fn current(app: &VectorcraftApp) -> Option<Result<Vec<KeptFont>, String>> {
    if app.services.kept_fonts.is_none() { Some(Ok(Vec::new())) } else { app.kept_fonts.fonts.clone() }
}

/// Once per frame while the dialog is open: does what a button asked for, and gives the dialog the
/// latest list.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some(action) = dialogs.with(|host| host.get_mut::<AddedFonts>().map(|dialog| dialog.action.take())) else { return };
    match action {
        Some(Action::Remove(digest)) => kept_fonts::remove(app, &digest),
        Some(Action::RemoveAll) => kept_fonts::remove_all(app),
        None => {}
    }
    let fonts = current(app);
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut::<AddedFonts>()
            && dialog.fonts != fonts
        {
            dialog.take_list(fonts);
            let message = match &dialog.fonts {
                None => return,
                Some(Err(e)) => crate::i18n::msg(e),
                Some(Ok(fonts)) if fonts.is_empty() => tl!("No fonts are kept in this browser.").into(),
                Some(Ok(fonts)) => crate::i18n::fmt(tl!("Font files kept in this browser: {count}"), &[("count", &fonts.len().to_string())]),
            };
            announce(ctx, message, Politeness::Polite);
        }
    });
}

#[cfg(test)]
mod tests;
