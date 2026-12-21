//! Install Plug-in from Archive: the plug-ins a `.zip` archive holds, in a list, for Install Plug-in… to install the
//! one picked ([`open`]). It opens while the Look Inside .zip Archives preference is on and the archive holds more
//! than one `.wasm` or `.vcplugin` plug-in. Install goes on as Install Plug-in… does with a plug-in file, its
//! approval included; Cancel installs nothing.
//!
//! Fields: `entry` (the plug-in's entry name in the archive, one of `entries`), `entries` (read only).
//!
//! The dialog lives on the window's dialog host. Install has no programmatic OK, so `ui.dialog.confirm` cannot press
//! it. An install that automation asked for, or that synthetic input started, stays automation's install.

use std::collections::HashMap;

use craft::behavior::{Selection, keyed};
use craft::ui::contract::{Bind, Props as _, SelectMode, ShowCollection as _, ShowContainer as _, Sizing};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::list::{List, ListRow};
use craft::ui::primitives::Revision;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::{DialogRole, FooterButton};
use egui::{Context, Ui};
use serde_json::{Value, json};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_plugins::permissions;

use crate::VectorcraftApp;

/// The key the dialog is known by: its id on the dialog stack, and the name `ui.installPlugin` documents.
pub const KEY: &str = "pluginArchive";

/// The rows the list shows before it scrolls.
const LIST_ROWS: u16 = 6;

/// What Install answers: the install params with the picked `entry`, whether automation asked for it, and the
/// file-access scope the dialog was opened in.
pub(crate) struct Chosen {
    module: Value,
    automated: bool,
    scope: ScopeHandle,
}

/// The Install Plug-in from Archive dialog on the window's dialog host; at most one is open.
pub(crate) struct PluginArchive {
    open: bool,
    /// The params Install Plug-in… was given (`path`, `replace`, `hash`), without `entry`, with the listed archive's
    /// `archiveHash`, so an archive changed since it was listed installs nothing.
    module: Value,
    automated: bool,
    /// The file-access scope of the request that opened the dialog. The install reads the archive again under both
    /// this scope and the scope of the frame that handles Install.
    scope: ScopeHandle,
    entries: Vec<String>,
    /// The list labels in entry order.
    labels: Vec<String>,
    entry: String,
}

impl StackDialog for PluginArchive {
    type Result = Chosen;

    fn id(&self) -> DialogId {
        dialog_id(KEY)
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Chosen>> {
        let picked = self.entries.contains(&self.entry);
        let Self { open, entries, labels, entry, .. } = self;
        let shown = Dialog::new(tl!("Install Plug-in from Archive"))
            .buttons(vec![
                FooterButton::new(tl!("Install"), DialogRole::Accept).enabled(picked),
                FooterButton::new(tl!("Cancel"), DialogRole::Cancel),
            ])
            .opened(Bind::bound(open))
            .show(ui, |ui, _| body(ui, entries, labels, entry));
        let output = shown.output;
        if output.picked == Some(0) && self.entries.contains(&self.entry) {
            let mut module = self.module.clone();
            module["entry"] = json!(self.entry);
            let automated = self.automated || WindowHost::of(ui.ctx()).injected_pass();
            return Some(DialogResult::Ok(Chosen { module, automated, scope: self.scope.clone() }));
        }
        output.closed.map(|_| DialogResult::Cancel)
    }

    fn json_fields(&self) -> Option<Value> {
        Some(json!({ "entry": self.entry, "entries": self.entries }))
    }

    fn set_json_field(&mut self, _ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        if field != "entry" {
            return Err(format!("Install Plug-in from Archive has no field `{field}` that can be set"));
        }
        let entry = value.as_str().ok_or("`entry` takes a string")?;
        if !self.entries.iter().any(|e| e == entry) {
            return Err(format!("the archive holds no plug-in {entry:?}"));
        }
        self.entry = entry.to_string();
        Ok(())
    }
}

/// Opens Install Plug-in from Archive on the plug-ins `entries` of the archive `module` names (`plugin.install`'s
/// params without `entry`), as automation's install when `automated`. Captures the calling thread's file-access
/// scope for the install and returns `{pending: "pluginArchive"}`.
pub(crate) fn open(app: &mut VectorcraftApp, module: Value, entries: Vec<String>, automated: bool) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or("the dialog host isn't available")?;
    let scope = ScopeHandle::capture();
    let mut counts = HashMap::new();
    let labels = entries
        .iter()
        .map(|name| {
            let (folder, file) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
            let file = permissions::display_text(file, permissions::MAX_SHOWN_FIELD);
            let folder = if folder.is_empty() {
                String::new()
            } else {
                format!(" ({})", permissions::display_text_tail(folder, permissions::MAX_SHOWN_FIELD))
            };
            let label = format!("{file}{folder}");
            let count = counts.entry(label.clone()).or_insert(0);
            *count += 1;
            if *count == 1 { label } else { format!("{file} [{count}]{folder}") }
        })
        .collect();
    let dialog = PluginArchive { open: true, module, automated, scope, entries, labels, entry: String::new() };
    dialogs.with(|host| host.open(dialog));
    Ok(json!({ "pending": KEY }))
}

/// Installs the plug-in Install picked under both the opening request's and the current frame's file-access scopes.
/// Runs once per frame. Cancel leaves an answer that installs nothing.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    // The host lock is released before the install runs.
    let Some(DialogResult::Ok(chosen)) = dialogs.with(|host| host.take::<PluginArchive>()) else { return };
    let Chosen { module, automated, scope } = chosen;
    if let Err(e) = scope.within_current().run(|| crate::io::install_module_as(app, module, automated)) {
        app.status(e);
    }
}

/// Shows the cached labels, with the full escaped paths in tooltips and accessible descriptions.
fn body(ui: &mut Ui, entries: &[String], labels: &[String], entry: &mut String) {
    let source = keyed(entries, |e: &String| e.clone());
    let selected = entries.iter().find(|e| *e == entry);
    let mut selection = selected.map(|e| Selection::single(e.clone())).unwrap_or_default();
    List::new(tl!("Plug-ins in the archive"))
        .select(SelectMode::Single)
        .rows_stamp(Revision::of(&selected).get())
        .min_rows(LIST_ROWS)
        .max_rows(LIST_ROWS)
        .selection(Bind::bound(&mut selection))
        .sizing(Sizing::FillWidth)
        .show_items(ui, &source, &mut |name, item| {
            let full = permissions::display_text(name, usize::MAX);
            ListRow::new(labels[item.at].clone()).tooltip(full.clone()).description(full)
        });
    if selection.items.first() != selected {
        *entry = selection.items.into_iter().next().unwrap_or_default();
    }
}
