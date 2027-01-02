//! WebAssembly plug-ins in the menus and their generated dialogs.
//!
//! Object › Plug-ins lists the installed object filters and generators (`plugin.dialog {id}`),
//! then Edit Generated Art…, Install Plug-in… and Reload Plug-ins. A generator with parameters
//! opens a hosted dialog `pluginGenerate`, whose OK draws new generated art (`plugin.generate`);
//! Edit Generated Art… opens it with a selected generated art object's parameters, and its OK draws
//! the object again (`plugin.editGenerated`). Effect › Plug-ins lists the live-effect plug-ins,
//! which open the effect dialog (`effect.dialog`). A filter with parameters opens a hosted dialog `plugin`: one row
//! per declared parameter, shown while its `visibleWhen` holds, with a live Preview, and OK keeps the
//! run as one undo step (`plugin.run`). A filter without parameters runs at once. A heavy filter (its
//! manifest's `budget`) has no Preview, since a run may take minutes: it runs in the background
//! ([`crate::plugin_runs`]). A light filter that reports its progress (plug-in API level 2 with the
//! `progress` permission) and calls no commands runs in the background too, with its progress and
//! Cancel, when it runs at once or when OK runs it without a kept preview ([`in_background`]). On the
//! web every filter and plug-in command run here goes to a worker, and their dialogs have no Preview
//! ([`crate::plugin_runs`]). A filter or live effect with commands of its own is a submenu named
//! after it, holding its item and then its commands; a command with parameters opens the same dialog
//! for them ([`open_command`]). A command whose manifest names another menu is listed in that menu
//! instead ([`place_commands`]), and one whose manifest lists context menus is also listed there
//! ([`context_commands`]). A dialog with a parameter of type `file` has no Preview: only the run OK
//! starts reads the files a person chose in it ([`super::plugin_files`]).
//! Object › Plug-ins starts with Apply Last Filter and Last Filter…, which run the filter that last
//! ran again with the same parameters or open its dialog with them, and a filter's dialog opens with
//! the parameters it last ran with in the session ([`LastFilters`]), without the files.
//! Exporters are formats of File › Export › Export As; one with parameters opens dialog
//! `pluginExport` once the file is picked, and its Export button writes the file. Importers open the
//! files File › Open finds no built-in format for, and File › Open With lists them; one with
//! parameters opens dialog `pluginImport` once the file is picked, and its Open button opens it.
//!
//! The one open filter, generator, export or import dialog is [`PluginDialog`]: what the hosted
//! dialog cannot hold (the plug-in, the live preview, the edited object, the export's or open's own
//! parameters) lives there, and
//! [`pump`] reads the dialog's values each frame and acts on its answer.
//!
//! [`InstallPrompt`] asks a person to approve a plug-in's permissions or heavy budget. What it
//! shows and installs is held by the app, not by the prompt; it takes no programmatic answer, so a
//! control request or synthetic input can't confirm it. Its OK takes no click, Enter or Space until
//! the question has been on screen in the focused window for [`APPROVAL_DELAY`], and that time
//! starts over for every new question and whenever the window loses the focus.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use vectorcraft_ui_dialogs::plugin::{CMD, command, label, lang};
pub use vectorcraft_ui_dialogs::plugin::{ContextCommand, context_commands, context_holds};
pub(crate) use vectorcraft_ui_dialogs::plugin::{effect_name, shown_name};

use craft::menu::Node;
use craft::ui::contract::{Bind, Show as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, HeldOk, HoldsOk, Prompt, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::patterns::presets::{NamedPresetEvent, PresetRow};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::{DialogRole, FooterButton};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_engine::cmd::plugin::InstallApproval;
use vectorcraft_plugins::manifest::color_value;
use vectorcraft_plugins::{Budget, ContextMenu, Kind, Manifest, ParamSpec, Plugin, permissions, registry};

use super::form;
use super::plugin_files::FileRows;
use super::preview::LivePreview;
use super::row_color::ColorForm;
use crate::VectorcraftApp;
use crate::menus::{Sep, c, cp, placeholder, sub};

/// The key of the hosted dialog of plug-in filters.
pub const KIND: &str = "plugin";

/// Object › Plug-ins' disabled row while no filter plug-in is installed.
pub const NO_FILTERS: &str = "No filter plug-ins installed";

/// Counts the app's menu titles in the path of a plug-in or script entry, whether or not it is
/// still installed. Names after Object › Plug-ins, Effect › Plug-ins, or File › Scripts are the
/// plug-in's or script's own names.
pub(crate) fn app_titles(parts: &[&str]) -> usize {
    match parts {
        ["Object" | "Effect", "Plug-ins", ..] | ["File", "Scripts", ..] => 2,
        _ => parts.len(),
    }
}

/// Translates the app's titles in a menu path. `own_names` marks the path of a plug-in or script
/// entry, whether or not it is still installed. See [`app_titles`].
pub(crate) fn translate_path<'a>(path: &'a str, own_names: bool, tr: impl Fn(&'a str) -> &'a str) -> String {
    let parts: Vec<&str> = path.split(" › ").collect();
    let titles = if own_names { app_titles(&parts) } else { parts.len() };
    parts.iter().enumerate().map(|(i, s)| if i < titles { tr(s) } else { s }).collect::<Vec<_>>().join(" › ")
}

/// Effect › Plug-ins' label for live effect `e`: its plug-in's name in the UI language, with an
/// ellipsis when it opens a dialog ([`label`]); the catalog's label once the plug-in is gone.
pub(crate) fn effect_item_label(e: &vectorcraft_effects::EffectInfo) -> &'static str {
    match vectorcraft_plugins::effect::plugin_id(e.id).and_then(registry::get) {
        Some(p) => label(&p.manifest().shown_name(lang()), !p.manifest().params.is_empty()),
        None => e.label,
    }
}

/// The menu label of plug-in item `key` (`plugin:<filter id>` or `effect:<effect id>`) in language
/// `code`, as [`object_menu`] and [`effect_menu`] show it in that language; `None` for any other key
/// or a plug-in that is not installed.
pub(crate) fn item_label_in(key: &str, code: &str) -> Option<&'static str> {
    let m = item_plugin(key)?;
    let m = m.manifest();
    Some(label(&m.shown_name(code), !m.params.is_empty()))
}

/// Menu path `group` of plug-in item `key` ([`item_label_in`]) with its plug-in's submenu, the
/// segment after Object › Plug-ins or Effect › Plug-ins, named in language `code`; `group` as it
/// is for an item without a submenu.
pub(crate) fn item_group_in(key: &str, group: &str, code: &str) -> String {
    // The submenu's name can have ` › ` in it: it is all the text after the app's titles.
    let parts: Vec<&str> = group.splitn(3, " › ").collect();
    match (parts.as_slice(), item_plugin(key)) {
        ([top, "Plug-ins", _], Some(plugin)) => format!("{top} › Plug-ins › {}", plugin.manifest().shown_name(code)),
        _ => group.to_string(),
    }
}

/// The plug-in of item `key` (`plugin:<filter id>` or `effect:<effect id>`), if it is installed.
fn item_plugin(key: &str) -> Option<Arc<Plugin>> {
    let id = match (key.strip_prefix("plugin:"), key.strip_prefix("effect:")) {
        (Some(id), _) => id,
        (_, Some(effect)) => vectorcraft_plugins::effect::plugin_id(effect)?,
        _ => return None,
    };
    registry::get(id)
}

/// A filter or live effect `plugin`'s item `own`, as the menu lists it: alone, or for a plug-in
/// with commands of its own, a submenu named after it holding `own` and then its commands. Each
/// command runs its command id (`plugin.<id>.<command>`), with an ellipsis when it has parameters,
/// whose dialog [`open_command`] opens. Names and labels are in the UI language.
fn with_commands(plugin: &Plugin, own: Node) -> Node {
    let m = plugin.manifest();
    if m.commands.is_empty() {
        return own;
    }
    let mut items = vec![own, Sep];
    items.extend(m.commands.iter().map(|command| {
        let id = registry::intern(&vectorcraft_engine::cmd::plugin::command_id(&m.id, &command.id));
        c(label(&m.shown_command_label(command, lang()), !command.params.is_empty()), id)
    }));
    sub(registry::intern(&m.shown_name(lang())), items)
}

/// Moves each plug-in command whose manifest's `menu` names another menu
/// ([`vectorcraft_plugins::MenuPlace`]) from its plug-in's submenu into that menu of `tree`: after
/// the built-in item its `after` names (with or without an ellipsis), or at the end of the menu.
/// Its label ends with the plug-in's name ([`vectorcraft_plugins::Command::menu_label`]).
/// Commands placed at the same spot are listed in plug-in id order and then in manifest order. A
/// plug-in's submenu left with its own item alone becomes that item. A command whose menu `tree`
/// doesn't have, or that [`vectorcraft_engine::cmd::plugin::placed_menu`] leaves in its plug-in's
/// submenu, stays there.
pub fn place_commands(tree: &mut [(&'static str, Vec<Node>)]) {
    let mut spots: Vec<(&'static [&'static str], Option<String>, Vec<Node>)> = Vec::new();
    for p in registry::list() {
        let m = p.manifest();
        if !matches!(m.kind, Kind::Filter | Kind::Effect) {
            continue;
        }
        for command in &m.commands {
            let Some(place) = &command.place else { continue };
            if vectorcraft_engine::cmd::plugin::placed_menu(&p, command).is_none() {
                continue;
            }
            // An `after` that names no built-in item of the menu means the end of it, as no `after` does.
            // The spot is the item's own label, so both labels of an item that switches are one spot.
            let after = place.after.as_deref().and_then(|a| {
                let menu = menu_at(tree, place.path)?;
                menu.iter().find(|it| is_anchor(it, anchor_key(a))).and_then(own_key).map(str::to_string)
            });
            let id = registry::intern(&vectorcraft_engine::cmd::plugin::command_id(&m.id, &command.id));
            let item = c(label(&m.shown_command_menu_label(command, lang()), !command.params.is_empty()), id);
            match spots.iter_mut().find(|s| s.0 == place.path && s.1 == after) {
                Some(s) => s.2.push(item),
                None => spots.push((place.path, after, vec![item])),
            }
        }
    }
    spots.retain(|s| menu_at(tree, s.0).is_some());
    if spots.is_empty() {
        return;
    }
    let placed: std::collections::HashSet<String> = spots
        .iter()
        .flat_map(|s| s.2.iter())
        .filter_map(|it| match it {
            Node::Item(i) => Some(i.command.id.clone()),
            _ => None,
        })
        .collect();
    // Plug-in submenus are under Object › Plug-ins and Effect › Plug-ins.
    for (_, items) in tree.iter_mut().filter(|(title, _)| matches!(*title, "Object" | "Effect")) {
        leave_out(items, &placed);
    }
    for (path, after, items) in spots {
        let Some(menu) = menu_at(tree, path) else { continue };
        let at = after.and_then(|a| menu.iter().position(|it| own_key(it) == Some(a.as_str()))).map_or(menu.len(), |i| i + 1);
        menu.splice(at..at, items);
    }
}

/// A label as `after` matches it: trimmed, without a closing ellipsis.
fn anchor_key(label: &str) -> &str {
    label.trim().trim_end_matches('…').trim_end()
}

/// Is `it` the built-in item or submenu labeled `key` ([`anchor_key`])? An item of
/// [`crate::menus::DYNAMIC_LABELS`] matches by the label of either of its states
/// ([`vectorcraft_engine::cmd::plugin::other_state`]). Items that list a plug-in are never an anchor.
fn is_anchor(it: &Node, key: &str) -> bool {
    let other = |l: &str| crate::menus::DYNAMIC_LABELS.contains(&l) && vectorcraft_engine::cmd::plugin::other_state(l).is_some_and(|o| o == key);
    own_key(it).is_some_and(|own| own == key || matches!(it, Node::Item(i) if other(&i.label)))
}

/// The label of `it` as [`anchor_key`] reads it, when `it` is a built-in item or submenu that can be
/// an anchor; `None` for an item that lists a plug-in.
fn own_key(it: &Node) -> Option<&str> {
    match it {
        Node::Item(i) if !crate::menus::lists_plugin(&i.command.id, &i.command.params) => Some(anchor_key(&i.label)),
        Node::Submenu { label, children, .. } if !crate::menus::holds_plugin_commands(children) => Some(anchor_key(label)),
        _ => None,
    }
}

/// The built-in menu of `tree` at `path`: a top-level menu, then its submenus by label.
fn menu_at<'a>(tree: &'a mut [(&'static str, Vec<Node>)], path: &[&str]) -> Option<&'a mut Vec<Node>> {
    let (first, rest) = path.split_first()?;
    let mut menu = &mut tree.iter_mut().find(|(title, _)| title == first)?.1;
    for segment in rest {
        menu = menu.iter_mut().find_map(|it| match it {
            Node::Submenu { label, children, .. } if label.as_str() == *segment && !crate::menus::holds_plugin_commands(children) => Some(children),
            _ => None,
        })?;
    }
    Some(menu)
}

/// Takes the commands in `placed` out of the plug-in submenus under `items`; a submenu left with no
/// command becomes its plug-in's own item.
fn leave_out(items: &mut [Node], placed: &std::collections::HashSet<String>) {
    for it in items.iter_mut() {
        let Node::Submenu { children, .. } = it else { continue };
        if !crate::menus::holds_plugin_commands(children) {
            leave_out(children, placed);
            continue;
        }
        children.retain(|c| !matches!(c, Node::Item(i) if placed.contains(&i.command.id)));
        if !children.iter().any(|c| matches!(c, Node::Item(i) if vectorcraft_engine::cmd::plugin::is_command_id(&i.command.id)))
            && let Some(own) = children.first().cloned()
        {
            *it = own;
        }
    }
}

/// The canvas context menu's Plug-ins submenu for the selection `ids`: a submenu per plug-in that
/// lists commands there, named after it, each item running its command on `ids`. `None` when no
/// installed plug-in lists a command there.
pub fn canvas_submenu(doc: &vectorcraft_doc::Document, ids: &[u64]) -> Option<Node> {
    let groups: Vec<Node> = context_commands(ContextMenu::Canvas, doc, ids)
        .into_iter()
        .map(|(name, commands)| {
            let items =
                commands.into_iter().map(|command| cp(command.label, command.command, json!({ "ids": ids })).enabled(command.enabled)).collect();
            sub(name, items)
        })
        .collect();
    (!groups.is_empty()).then_some(sub("Plug-ins", groups))
}

/// Can the canvas context menu's item for plug-in command `id` with `p` be chosen? Only an item
/// that carries `ids` ([`canvas_submenu`]) has a condition; every other item can.
pub fn canvas_item_enabled(app: &VectorcraftApp, id: &str, p: &Value) -> bool {
    let Some(ids) = p.get("ids").and_then(Value::as_array) else { return true };
    let Some((_, c)) = vectorcraft_engine::cmd::plugin::command_of(id) else { return true };
    let Some(place) = c.context.iter().find(|p| p.menu == ContextMenu::Canvas) else { return true };
    let ids: Vec<u64> = ids.iter().filter_map(Value::as_u64).collect();
    app.session.active().is_some_and(|st| context_holds(&st.doc, &ids, place.when))
}

/// Object › Plug-ins: the installed object filters (each with its commands, if it has any) and
/// generators by their names in the UI language, then Edit Generated Art…, Install Plug-in…, Reload
/// Plug-ins and Plug-ins That Didn't Load… ([`super::failed_plugins`]).
pub fn object_menu() -> Vec<Node> {
    let mut items: Vec<Node> = registry::list()
        .iter()
        .filter(|p| matches!(p.manifest().kind, Kind::Filter | Kind::Generator))
        .map(|p| {
            let m = p.manifest();
            with_commands(p, cp(label(&m.shown_name(lang()), !m.params.is_empty()), "plugin.dialog", json!({ "id": p.id() })))
        })
        .collect();
    if items.is_empty() {
        items.push(placeholder(NO_FILTERS));
    }
    items.extend([
        Sep,
        c(EDIT_GENERATED, EDIT_COMMAND),
        c("Install Plug-in…", "ui.installPlugin"),
        c("Reload Plug-ins", "plugin.reload"),
        c("Plug-ins That Didn't Load…", super::failed_plugins::COMMAND),
    ]);
    items
}

/// File › Open With's disabled row while no importer plug-in is installed.
pub const NO_IMPORTERS: &str = "No importer plug-ins installed";

/// File › Open With: the installed importers (`file.openWith {importer}`), each by its name in the
/// UI language.
pub fn open_with_menu() -> Vec<Node> {
    let items: Vec<Node> = vectorcraft_plugins::import::installed()
        .iter()
        .map(|p| {
            let importer = vectorcraft_plugins::export::format_id(p.id());
            cp(label(&p.manifest().shown_name(lang()), true), "file.openWith", json!({ "importer": importer }))
        })
        .collect();
    if items.is_empty() { vec![placeholder(NO_IMPORTERS)] } else { items }
}

/// Effect › Plug-ins: the live-effect plug-ins, each with its commands if it has any (`None`
/// while none is installed). Effects without options apply at once, as built-in ones do.
pub fn effect_menu() -> Option<Node> {
    let items: Vec<Node> = vectorcraft_effects::plugin_effects()
        .into_iter()
        .map(|e| {
            let label = effect_item_label(&e);
            let own = match e.defaults.as_object().is_some_and(|o| o.is_empty()) {
                true => cp(label, "effect.apply", json!({ "effect": e.id })),
                false => cp(label, "effect.dialog", json!({ "effect": e.id })),
            };
            match vectorcraft_plugins::effect::plugin_id(e.id).and_then(registry::get) {
                Some(plugin) => with_commands(&plugin, own),
                None => own,
            }
        })
        .collect();
    (!items.is_empty()).then_some(sub("Plug-ins", items))
}

/// The open filter, export or import dialog: its id on the host and what the app keeps beside it.
pub(crate) struct PluginDialog {
    id: DialogId,
    kind: Opened,
    presets: PresetTarget,
}

/// Settings by hosted dialog and preset name.
pub type SavedPresets = BTreeMap<String, BTreeMap<String, Map<String, Value>>>;

/// The dialog's own parameter schema and its key in VectorCraft's preferences.
struct PresetTarget {
    key: String,
    manifest: Manifest,
    /// The color profiles that the dialog's presets were last listed under ([`Self::show`]).
    profiles: Arc<Cms>,
    /// The values that the dialog held when its presets were last listed.
    fields: DialogFields,
}

impl PresetTarget {
    /// The presets under `key` for the parameters of `manifest`, not listed in a dialog yet.
    fn new(key: String, manifest: Manifest) -> Self {
        Self { key, manifest, profiles: cms::active(), fields: DialogFields::default() }
    }

    /// Whether `dialog` holds other values than when its presets were last listed, or other color profiles are active: a
    /// preset can hold the same colors as the dialog then, or no longer.
    fn outdated(&self, dialog: &HostedParamDialog) -> bool {
        !Arc::ptr_eq(&cms::active(), &self.profiles) || *dialog.fields() != self.fields
    }

    /// `values` as the manifest takes them, without the file parameters: a preset holds no chosen file and leaves the
    /// dialog's file rows as they are.
    fn resolved(&self, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let mut values = values.clone();
        values.retain(|key, _| !self.is_file(key));
        let mut resolved = self.manifest.resolve_params(&Value::Object(values)).map_err(|error| error.to_string())?;
        resolved.retain(|key, _| !self.is_file(key));
        Ok(resolved)
    }

    fn is_file(&self, key: &str) -> bool {
        self.manifest.file_params().any(|file| file == key)
    }

    /// The values of a preset: `values` as the manifest takes them ([`Self::resolved`]), with each RGB color as display
    /// sRGB hex. An RGB color object holds numbers of the RGB space active now, and hex is the same color in every document.
    fn preset_values(&self, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let mut resolved = self.resolved(values)?;
        for (key, _) in self.manifest.params.iter().filter(|(_, param)| matches!(param.spec, ParamSpec::Color { .. })) {
            let Some(value) = resolved.get_mut(key) else { continue };
            if let Some(hex) = values.get(key).filter(|given| given.is_string()) {
                *value = hex.clone();
            } else if let Some(color @ Color::Rgb { .. }) = color_value(value) {
                *value = ColorForm::DisplayText.of_color(&color);
            }
        }
        Ok(resolved)
    }

    /// Lists the presets of `saved` in `dialog`, whose rows are `params`, compared with the values that it holds now. The
    /// dialog applies the first values under a name, so those are always the preset's own. The preset that is the same as
    /// the dialog's values has these as a second entry, which only makes it the current one. They come first for the
    /// preset `created`, which was just saved from the dialog's values: applying it then edits none of them.
    fn show(&mut self, saved: &SavedPresets, params: &[Param], dialog: &mut HostedParamDialog, created: Option<&str>) {
        (self.profiles, self.fields) = (cms::active(), dialog.fields().clone());
        // Without a parameter that is not a file, a preset would hold nothing.
        // The hosted control exposes its picker under "preset", also a valid legacy parameter name.
        if self.manifest.params.iter().all(|(key, _)| self.is_file(key)) || params.iter().any(|param| param.key == "preset") {
            return;
        }
        let mut rows = Vec::new();
        let mut values = Vec::new();
        for (name, value) in saved.get(&self.key).into_iter().flatten() {
            let row = PresetRow::item(name.clone(), name.clone(), 0);
            match self.preset_values(value) {
                Ok(resolved) => {
                    rows.push(row);
                    let preset = dialog_fields(params, &resolved);
                    let held = with_held_objects(params, preset.clone(), dialog.fields());
                    let mut entries = if held == preset { vec![preset] } else { vec![preset, held] };
                    if created == Some(name.as_str()) {
                        entries.reverse();
                    }
                    values.extend(entries.into_iter().map(|entry| (name.clone(), entry)));
                }
                Err(error) => rows.push(row.dimmed(true).tooltip(error)),
            };
        }
        dialog.set_presets(rows, values, Vec::new());
    }

    /// Carries out `event`. A dialog keeps its entry when its last preset goes: saving the settings without the entry
    /// would also delete the presets another window added to it.
    fn edit(&self, saved: &mut SavedPresets, event: NamedPresetEvent<String>, values: &Map<String, Value>) -> Result<(), String> {
        if let Some(presets) = saved.get_mut(&self.key) {
            return self.edit_presets(presets, event, values);
        }
        let mut presets = BTreeMap::new();
        self.edit_presets(&mut presets, event, values)?;
        if !presets.is_empty() {
            saved.insert(self.key.clone(), presets);
        }
        Ok(())
    }

    fn edit_presets(
        &self,
        presets: &mut BTreeMap<String, Map<String, Value>>,
        event: NamedPresetEvent<String>,
        values: &Map<String, Value>,
    ) -> Result<(), String> {
        let check_name = |name: &str, except: Option<&str>| {
            if name.is_empty() {
                return Err("a preset needs a name".to_string());
            }
            let folded = name.to_lowercase();
            if presets.keys().any(|existing| Some(existing.as_str()) != except && existing.to_lowercase() == folded) {
                return Err(format!("a preset named `{name}` exists"));
            }
            Ok(())
        };
        match event {
            NamedPresetEvent::Create { name, .. } => {
                let name = name.trim();
                check_name(name, None)?;
                presets.insert(name.to_owned(), self.preset_values(values)?);
            }
            NamedPresetEvent::Rename { key, text, .. } => {
                let name = text.trim();
                check_name(name, Some(&key))?;
                if let Some(values) = presets.remove(&key) {
                    presets.insert(name.to_owned(), values);
                }
            }
            NamedPresetEvent::Delete(name) => {
                presets.remove(&name);
            }
            _ => {}
        }
        Ok(())
    }
}

/// What a [`PluginDialog`] is for. `params` is every row the plug-in declares, hidden ones too: the
/// dialog shows only those whose `visibleWhen` holds, and its values keep the rest.
pub(crate) enum Opened {
    /// A filter's own dialog (`command` is `None`), or the dialog of one of its commands.
    Filter {
        plugin: String,
        command: Option<String>,
        /// The undo step's name, as the preview and the commit report it.
        label: String,
        preview: LivePreview,
        /// Whether the dialog has a Preview.
        light: bool,
        /// Whether the Preview check box was on at the last pass.
        previewing: bool,
        /// Whether the last preview failed.
        refused: bool,
        params: Arc<[Param]>,
        /// The explicit objects this dialog was opened to filter.
        ids: Option<Value>,
        use_selection: bool,
        /// The only document a dialog with an explicit target can filter.
        doc: Option<u64>,
        /// The files a person chose in it, when it has file rows.
        files: Option<FileRows>,
    },
    /// A generator's parameters: for new generated art (`edit` is `None`), or for drawing the
    /// generated art object `edit` names again. `serial` is the installation ([`Plugin::serial`])
    /// whose parameters the rows are.
    Generate { plugin: String, serial: u64, edit: Option<EditTarget>, params: Arc<[Param]> },
    /// An exporter's parameters, with Export As's own parameters (`format`, `path`, …) kept for Export.
    Export {
        plugin: String,
        export: Value,
        export_as_scope: Option<super::export_as::Scope>,
        /// The drawing the dialog opened on and its revert count then: Export writes that drawing.
        document: Option<(u64, u64)>,
        params: Arc<[Param]>,
    },
    /// An importer's parameters, with Open With's own parameters (`path`, `importer`, `picked`) kept for Open;
    /// `bytes` holds the file the web's picker answered (`open` then names it with `name`).
    Import { plugin: String, open: Value, bytes: Option<Arc<[u8]>>, params: Arc<[Param]> },
    /// The parameters of the plug-in's tool, whose id is `tool`; `serial` is the installation
    /// ([`Plugin::serial`]) whose parameters the rows are.
    Tool { plugin: String, serial: u64, tool: String, params: Arc<[Param]> },
}

impl PluginDialog {
    pub(crate) fn owner(&self) -> Option<(DialogId, u64)> {
        let uid = match &self.kind {
            Opened::Filter { doc, .. } => *doc,
            Opened::Export { document, .. } => document.map(|(uid, _)| uid),
            Opened::Generate { edit, .. } => edit.as_ref().and_then(|target| target.doc),
            Opened::Import { .. } | Opened::Tool { .. } => None,
        }?;
        Some((self.id, uid))
    }

    /// Its id on the host.
    pub(crate) fn id(&self) -> DialogId {
        self.id
    }

    /// Its file rows, when this is opening `opened` of a dialog ([`FileRows::opened`]).
    pub(super) fn files(&self, opened: u64) -> Option<&FileRows> {
        match &self.kind {
            Opened::Filter { files: Some(files), .. } if files.opened() == opened => Some(files),
            _ => None,
        }
    }

    /// [`PluginDialog::files`], to change them.
    pub(super) fn files_mut(&mut self, opened: u64) -> Option<&mut FileRows> {
        match &mut self.kind {
            Opened::Filter { files: Some(files), .. } if files.opened() == opened => Some(files),
            _ => None,
        }
    }

    /// Whether the dialog is an importer's whose Open opens a file the picker chose, which is read off the UI thread
    /// where the app can.
    #[cfg(test)]
    pub(crate) fn opens_picked(&self) -> bool {
        matches!(&self.kind, Opened::Import { open, .. } if open["picked"] == true)
    }

    /// The plug-in command a command's dialog runs and the objects it runs on, if a context menu
    /// gave them; `None` for any other dialog.
    #[cfg(test)]
    pub(crate) fn runs_command(&self) -> Option<(&str, Option<&Value>)> {
        match &self.kind {
            Opened::Filter { command: Some(c), ids, .. } => Some((c.as_str(), ids.as_ref())),
            _ => None,
        }
    }
}

impl Opened {
    fn plugin(&self) -> &str {
        match self {
            Opened::Filter { plugin, .. }
            | Opened::Generate { plugin, .. }
            | Opened::Export { plugin, .. }
            | Opened::Import { plugin, .. }
            | Opened::Tool { plugin, .. } => plugin,
        }
    }

    fn params(&self) -> &Arc<[Param]> {
        match self {
            Opened::Filter { params, .. }
            | Opened::Generate { params, .. }
            | Opened::Export { params, .. }
            | Opened::Import { params, .. }
            | Opened::Tool { params, .. } => params,
        }
    }

    /// Whether the plug-in, or the command the dialog is for, is no longer installed. A dialog with
    /// file rows is for one installation: another one in its place was not given the files.
    fn gone(&self) -> bool {
        match self {
            Opened::Filter { files: Some(files), .. } if files.plugin().is_none() => true,
            Opened::Filter { command: Some(c), .. } => vectorcraft_engine::cmd::plugin::command_of(c).is_none(),
            other => registry::get(other.plugin()).is_none(),
        }
    }

    /// Whether the dialog is a command's opened on a document that is not the active one.
    fn elsewhere(&self, app: &VectorcraftApp) -> bool {
        match self {
            Opened::Filter { doc: Some(uid), .. } => app.session.active().is_none_or(|st| st.uid != *uid),
            _ => false,
        }
    }

    /// Rolls back the filter dialog's shown preview, unless another document is the active one,
    /// whose edit in progress it leaves alone.
    fn roll_back(self, app: &mut VectorcraftApp) {
        let elsewhere = self.elsewhere(app);
        if let Opened::Filter { preview, .. } = self
            && !elsewhere
        {
            preview.cancel(app);
        }
    }
}

/// How a hosted plug-in dialog looks.
struct Look {
    /// The plug-in the dialog is for.
    plugin: String,
    /// The plug-in command the dialog is for (`plugin.<plug-in id>.<command id>`); `None` for the
    /// plug-in's own dialog.
    command: Option<String>,
    /// The heading once the plug-in or command is gone: its manifest's own text ([`Look::heading`]).
    title: String,
    /// The plug-in's description, drawn above the rows.
    description: String,
    /// The Preview check box.
    previews: bool,
    /// The note of a heavy filter that it runs in the background.
    note: bool,
    /// The accepting button's label when it is not OK.
    ok: Option<&'static str>,
}

impl Look {
    /// The heading ([`heading`]), read each time the dialog is built so a change of language shows at once.
    fn heading(&self) -> String {
        heading(&self.plugin, self.command.as_deref(), &self.title)
    }
}

/// The heading of the dialog of plug-in `plugin`, or of its command `command`
/// (`plugin.<plug-in id>.<command id>`): the command's label, else the plug-in's name, in the UI language as menus
/// show it; `gone` once the plug-in or command is no longer installed.
pub(super) fn heading(plugin: &str, command: Option<&str>, gone: &str) -> String {
    let shown = match command {
        None => shown_name(plugin),
        Some(c) => vectorcraft_engine::cmd::plugin::command_of(c).map(|(p, c)| p.manifest().shown_command_label(&c, lang())),
    };
    shown.unwrap_or_else(|| gone.to_string())
}

/// The builder of a hosted plug-in dialog over its shared rows and tabs, after the description.
/// The rows are made again in the UI
/// language when it changes while the dialog is open; the field values stay as they are. With `defaults`, the dialog has a
/// Reset button that sets them.
fn build(
    key: &'static str,
    m: Manifest,
    look: Look,
    defaults: Option<DialogFields>,
    canvas: Option<egui::Id>,
) -> impl for<'b> Fn(&'b mut DialogFields) -> ParamDialog<'b> + Send + 'static {
    let rows_in = std::sync::Mutex::new((lang(), form::plugin_layout(&m)));
    move |fields| {
        let (shared, tabs) = {
            let mut made = rows_in.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if made.0 != lang() {
                *made = (lang(), form::plugin_layout(&m));
            }
            made.1.clone()
        };
        let mut rows = Vec::with_capacity(shared.len() + 1);
        if !look.description.is_empty() {
            rows.push(Param::read_only_text("description", "", look.description.clone()).full_width());
        }
        // Native rows enforce their conditions; filtering by parameter names here would
        // discard the section headers and lose a hidden field's paired position.
        rows.extend(shared);
        // These tabs contain form fields, so the outer dialog owns their scrolling.
        let mut dialog = ParamDialog::new(key, look.heading(), Cow::Owned(rows))
            .tabs(tabs)
            .collection_body(false)
            .previews(look.previews)
            .values(Bind::bound(fields));
        if let Some(defaults) = &defaults {
            dialog = dialog.reset_to(defaults.clone()).reset_button(true);
        }
        if let Some(canvas) = canvas.filter(|_| look.previews) {
            dialog = dialog.canvas(canvas);
        }
        if let Some(ok) = look.ok {
            dialog = dialog.ok_label(ok.into());
        }
        if look.note {
            let note = tl!("It may take minutes, so it runs in the background, where you can cancel it.");
            dialog = dialog.below(move |ui, _| {
                Text::new(note).shade(Shade::Muted).show(ui);
            });
        }
        dialog
    }
}

/// The key of the color that the color row `key` was given ([`dialog_fields`]).
fn given_key(key: &str) -> String {
    format!("__{key}Given")
}

/// What the dialog's `rows` hold for the parameters `values`. A color row holds the display color of a hex code. A color
/// object, whose numbers are another display color once the document has another profile, and text that is not exactly
/// that color go along under [`given_key`] with the hex code; for the others the key is null. The opening values, each
/// preset and the values of Reset all have the key.
fn dialog_fields(rows: &[Param], values: &Map<String, Value>) -> DialogFields {
    let mut fields = form::fields_in(ColorForm::DisplayText, rows, values);
    for row in rows.iter().filter(|row| matches!(row.kind, ParamKind::Color { .. })) {
        let hex = fields.color(&row.key).map(|shown| ColorForm::DisplayText.stored(shown));
        let value = values.get(&row.key);
        let given = match (hex, value.and_then(color_value)) {
            (Some(hex), Some(color)) => {
                let exact = value.is_some_and(Value::is_string) && color_value(&hex).as_ref() == Some(&color);
                if exact { Value::Null } else { json!({"color": color, "hex": hex}) }
            }
            _ => Value::Null,
        };
        fields.set(given_key(&row.key), FieldValue::Json(given));
    }
    fields
}

/// The defaults of `manifest` ([`Manifest::defaults`]), with each color that it declares as a hex code as that text, which
/// is the same color in every document.
fn declared_defaults(manifest: &Manifest) -> Map<String, Value> {
    let mut values = manifest.defaults();
    for (key, param) in &manifest.params {
        if let ParamSpec::Color { default } = &param.spec
            && default.is_string()
        {
            values.insert(key.clone(), default.clone());
        }
    }
    values
}

/// `preset`, the values of a preset, or the same values with the color objects that the dialog holds in `held` when the
/// dialog holds all of them under the profiles active now: a preset holds hex codes, and the dialog shows a preset as the
/// current one when it holds the same values. A preset that changes any field keeps its hex codes.
fn with_held_objects(rows: &[Param], preset: DialogFields, held: &DialogFields) -> DialogFields {
    let mut matched = preset.clone();
    for row in rows.iter().filter(|row| matches!(row.kind, ParamKind::Color { .. })) {
        let key = given_key(&row.key);
        let hex = preset.color(&row.key).map(|shown| ColorForm::DisplayText.stored(shown));
        let as_text = matches!(preset.get(&key), Some(FieldValue::Json(Value::Null)));
        if as_text
            && let (Some(hex), Some(FieldValue::Json(given))) = (hex, held.get(&key))
            && given.get("color").and_then(color_value).is_some_and(|color| color_value(&hex) == Some(color))
            && given.get("hex") == Some(&hex)
        {
            let given = given.clone();
            matched.set(key, FieldValue::Json(given));
        }
    }
    if matched.iter().all(|(key, value)| held.get(key) == Some(value)) { matched } else { preset }
}

/// The parameters for the dialog's values `fields` ([`dialog_fields`]). A color row writes its hex code, or the color that
/// it was given while it has the same hex code.
fn dialog_values(rows: &[Param], fields: &DialogFields) -> Map<String, Value> {
    let mut values = form::json_in(ColorForm::DisplayText, rows, fields);
    for row in rows.iter().filter(|row| matches!(row.kind, ParamKind::Color { .. })) {
        if let Some(FieldValue::Json(given)) = fields.get(&given_key(&row.key))
            && let (Some(color), Some(value)) = (given.get("color"), values.get_mut(&row.key))
            && given.get("hex") == Some(&*value)
        {
            *value = color.clone();
        }
    }
    values
}

/// Opens the hosted dialog `key` for plug-in manifest `m` (an instance per `instance`) with its rows
/// at `values`, closing the one open before → its id on the host and its rows.
fn open_hosted(
    app: &mut VectorcraftApp,
    key: &'static str,
    instance: &str,
    m: Manifest,
    values: Map<String, Value>,
    look: Look,
) -> Result<(DialogId, Arc<[Param]>, PresetTarget), String> {
    let (Some(ctx), Some(dialogs)) = (app.ui_ctx.clone(), app.dialogs()) else { return Err("no window".into()) };
    close_open(app);
    let all: Arc<[Param]> = form::plugin_params(&m, &values).into();
    let fields = dialog_fields(&all, &values);
    let with_files = m.file_params().next().is_some();
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    // A refused run leaves the dialog open, with the files chosen in it.
    let held = look.command.is_some() || with_files;
    let scope = if look.command.is_some() { "command" } else { key };
    let mut presets = PresetTarget::new(format!("{scope}/{instance}"), m.clone());
    let defaults = (key == TOOL_KIND).then(|| dialog_fields(&all, &declared_defaults(&m)));
    let mut dialog = HostedParamDialog::new(&ctx, key, fields, build(key, m, look, defaults, canvas)).instance(instance.to_string());
    presets.show(&app.ui.plugin_presets, &all, &mut dialog, None);
    let dialog = if held { dialog.held_ok() } else { dialog };
    let id = dialogs.with(|host| host.open(dialog));
    Ok((id, all, presets))
}

/// Closes the open plug-in dialog, if any, rolling back its preview.
fn close_open(app: &mut VectorcraftApp) {
    let Some(old) = app.plugin_dialog.take() else { return };
    if let (Some(ctx), Some(dialogs)) = (app.ui_ctx.clone(), app.dialogs()) {
        dialogs.with(|host| host.cancel_by_id(&ctx, old.id));
    }
    old.kind.roll_back(app);
}

/// Object › Plug-ins' first items: Apply Last Filter, which runs the filter that last ran again with
/// the same parameters, and Last Filter…, which opens its dialog with them. Each is named after the
/// filter once one has run ([`last_filter_name`]).
pub fn last_filter_menu() -> Vec<Node> {
    vec![c("Apply Last Filter", APPLY_LAST), c("Last Filter…", LAST), Sep]
}

/// Apply Last Filter's command id.
pub const APPLY_LAST: &str = "plugin.applyLastFilter";

/// Last Filter…'s command id.
pub const LAST: &str = "plugin.lastFilter";

/// The error of Apply Last Filter and Last Filter… when no filter can run again: none ran in this
/// session, or the one that ran last was removed or installed again, or its parameters no longer fit it.
pub const NO_LAST_FILTER: &str = "no plug-in filter to repeat: run one from Object › Plug-ins first";
const FILTER_DOCUMENT_CHANGED: &str = "The filter dialog closed because the active document changed";

/// The most filters whose last parameters [`LastFilters`] keeps.
const MAX_REMEMBERED: usize = 64;

/// The parameters filter `id` last ran with, as its manifest resolved them, and the installation
/// that ran with them (its [`Plugin::serial`]; installing the plug-in again gives it a new one).
#[derive(Clone, Debug, PartialEq)]
struct Used {
    id: String,
    serial: u64,
    params: Map<String, Value>,
}

/// The parameters each object filter last ran with in this session (`plugin.run`), the filter that
/// ran last at the end, for at most [`MAX_REMEMBERED`] filters. They are never saved.
#[derive(Default)]
pub struct LastFilters {
    used: Vec<Used>,
}

impl LastFilters {
    /// The id of the filter that ran last, whether or not it can run again.
    pub fn last_id(&self) -> Option<&str> {
        self.used.last().map(|u| u.id.as_str())
    }
}

/// Notes a `plugin.run` with params `p` that succeeded: its filter ran last, with the
/// parameters its manifest resolves from `p`. Anything else (not a filter, parameters the manifest
/// refuses) is not noted.
pub(crate) fn record(app: &mut VectorcraftApp, p: &Value) {
    let Some(plugin) = p.get("id").and_then(Value::as_str).and_then(registry::get) else { return };
    let m = plugin.manifest();
    if m.kind != Kind::Filter {
        return;
    }
    let Ok(params) = m.resolve_params(&vectorcraft_engine::cmd::plugin::plugin_params(p)) else { return };
    let used = &mut app.last_filters.used;
    used.retain(|u| u.id != m.id);
    used.push(Used { id: m.id.clone(), serial: plugin.serial(), params });
    if used.len() > MAX_REMEMBERED {
        used.remove(0);
    }
}

/// The plug-in registry's revision before a command runs, for [`after_command`].
pub(crate) fn before_command() -> u64 {
    registry::revision()
}

/// After command `id` with `params` ran with result `r`, the registry at revision `before` when it
/// started: a `plugin.run` that succeeded, or each `plugin.run` step of a batch that succeeded
/// (`command.batch`, or `action.batch` on at least one file or data set) in the order they ran, is
/// noted ([`record`]), so the last one is the filter that ran last.
pub(crate) fn after_command(app: &mut VectorcraftApp, id: &str, params: &Value, r: &Result<Value, String>, before: u64) {
    // A strip torn off a group whose first tool was a plug-in's has no tools left to show once the
    // plug-in is removed or one of another kind is installed over it, also by a step of a batch.
    if registry::revision() != before {
        let bars = app.ui.custom_toolbars.iter().map(|bar| crate::toolbar::Owner::Toolbar(bar.id));
        for owner in bars.chain([crate::toolbar::Owner::Tools]).collect::<Vec<_>>() {
            crate::toolbar::close_gone_strips(app, &owner);
        }
    }
    let Ok(reply) = r else { return };
    // Action Batch returns success even when files or data sets fail, and runs every step on each
    // one that doesn't.
    let played = |v: &Value| v.get("count").and_then(Value::as_u64).unwrap_or(0) > v.get("failed").and_then(Value::as_u64).unwrap_or(0);
    match id {
        CMD => record(app, params),
        "command.batch" | "action.batch" if id == "command.batch" || played(reply) => {
            let steps = params.get("commands").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            // `command.batch` returns each step's result; Action Batch returns none.
            let results = reply.get("results").and_then(Value::as_array);
            // Every filter step is noted in the order the steps ran, so the last one is the filter
            // that ran last and a filter that ran twice keeps its newest parameters.
            for (at, s) in steps.iter().enumerate().filter(|(_, s)| step_id(s) == Some(CMD)) {
                let p = s.get("params").unwrap_or(&Value::Null);
                let ran = p.get("id").and_then(Value::as_str).unwrap_or_default();
                // The plug-in installed under the id now is the one that ran when no later step may
                // have changed it, or when it was installed before the batch (installing gives a new
                // serial).
                let changed_later = (at + 1..steps.len()).any(|i| may_change(&steps[i], results.and_then(|r| r.get(i)), ran));
                let installed_before = registry::get(ran).is_some_and(|q| q.serial() <= before);
                match changed_later && !installed_before {
                    true => forget(app, p),
                    false => record(app, p),
                }
            }
        }
        _ => {}
    }
}

/// The command id of batch step `s`.
fn step_id(s: &Value) -> Option<&str> {
    s.get("command").and_then(Value::as_str)
}

/// Whether batch step `s`, which returned `result` if the batch reports it, may have installed,
/// removed or reloaded plug-in `id`: a removal names its id, an install reports the id it installed,
/// a retry the ids it installed, and a reload, or an install or retry whose result is not known, may
/// change any plug-in.
fn may_change(s: &Value, result: Option<&Value>, id: &str) -> bool {
    match step_id(s) {
        Some("plugin.remove") => s.get("params").and_then(|p| p.get("id")).and_then(Value::as_str) == Some(id),
        Some("plugin.install") => result.and_then(|r| r.get("id")).and_then(Value::as_str).is_none_or(|i| i == id),
        Some("plugin.retry") => result
            .and_then(|r| r.get("retried"))
            .and_then(Value::as_array)
            .is_none_or(|rows| rows.iter().any(|row| row.get("id").and_then(Value::as_str) == Some(id))),
        Some("plugin.reload") => true,
        _ => false,
    }
}

/// Notes the filter `plugin.run` params `p` name as the one that ran last, without parameters or a
/// module, so that Apply Last Filter and Last Filter… stay off until a filter runs again.
fn forget(app: &mut VectorcraftApp, p: &Value) {
    let Some(id) = p.get("id").and_then(Value::as_str) else { return };
    let used = &mut app.last_filters.used;
    used.retain(|u| u.id != id);
    // Serial 0 belongs to no installed plug-in.
    used.push(Used { id: id.to_string(), serial: 0, params: Map::new() });
    if used.len() > MAX_REMEMBERED {
        used.remove(0);
    }
}

/// Filter `id`'s last parameters, while the installation that ran with them is still installed under
/// its id and its manifest takes them as they are.
fn remembered(app: &VectorcraftApp, id: &str) -> Option<(Arc<Plugin>, Map<String, Value>)> {
    let used = app.last_filters.used.iter().find(|u| u.id == id)?;
    let plugin = registry::get(id).filter(|p| p.manifest().kind == Kind::Filter && p.serial() == used.serial)?;
    let params = Value::Object(used.params.clone());
    plugin.manifest().resolve_params(&params).ok().filter(|r| *r == used.params)?;
    Some((plugin, used.params.clone()))
}

/// The filter that ran last and its parameters, while it can run again with them ([`remembered`]).
pub(crate) fn last_filter(app: &VectorcraftApp) -> Option<(Arc<Plugin>, Map<String, Value>)> {
    remembered(app, app.last_filters.last_id()?)
}

/// The name Apply Last Filter and Last Filter… show once a filter ran that can run again
/// ([`last_filter`]): the filter's own name, without an ellipsis at its end and with hidden
/// characters shown as escapes, as a submenu named after a plug-in shows it. `None` before.
pub(crate) fn last_filter_name(app: &VectorcraftApp) -> Option<String> {
    let (plugin, _) = last_filter(app)?;
    let name = plugin.manifest().name.trim().trim_end_matches('…').trim_end().to_string();
    Some(permissions::display_text(&name, permissions::MAX_SHOWN_NAME))
}

/// `plugin.applyLastFilter`: runs the filter that ran last again, with the same parameters, on the
/// selection, without its dialog, as its menu item runs it ([`run`]). A filter with file parameters
/// opens its dialog instead ([`open_last`]): its files were for the run they were chosen for.
pub fn apply_last(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.session.active().ok_or("no document open")?;
    let (plugin, params) = last_filter(app).ok_or(NO_LAST_FILTER)?;
    if plugin.manifest().file_params().next().is_some() {
        return open_last(app);
    }
    let p = json!({"id": plugin.id(), "params": params, "useSelection": true});
    run(app, &plugin, p)
}

/// `plugin.lastFilter`: opens the dialog of the filter that ran last with the parameters it ran
/// with; one without parameters runs at once, as its menu item runs it.
pub fn open_last(app: &mut VectorcraftApp) -> Result<Value, String> {
    let doc = app.session.active().ok_or("no document open")?.uid;
    let (plugin, params) = last_filter(app).ok_or(NO_LAST_FILTER)?;
    vectorcraft_engine::cmd::plugin::validate_filter_selection(&app.session).map_err(|error| error.to_string())?;
    if plugin.manifest().params.is_empty() {
        return run(app, &plugin, json!({"id": plugin.id(), "params": params, "useSelection": true}));
    }
    let m = plugin.manifest();
    let target = FilterTarget { command: None, ids: None, doc };
    open_filter(app, &plugin, m.clone(), Some(target), m.name.trim_end_matches('…').to_string(), params)?;
    Ok(Value::Null)
}

/// `plugin.dialog {id, params?}`: run filter or generator `id` at once when it takes no parameters
/// or `params` are given, else open its dialog prefilled with the parameters a filter last ran with
/// in this session ([`remembered`]), or with its defaults.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let id = p.get("id").and_then(Value::as_str).ok_or("missing `id` (see plugin.list)")?;
    let plugin = registry::get(id).ok_or_else(|| format!("no plug-in {id:?} is installed"))?;
    let m = plugin.manifest();
    match m.kind {
        Kind::Filter => {}
        Kind::Generator => {
            let given = p.get("params");
            if given.is_some_and(|value| !value.is_object()) {
                return Err(vectorcraft_plugins::Error::Params("plug-in parameters must be a JSON object".into()).to_string());
            }
            if m.params.is_empty() || given.is_some() {
                return app.run(GENERATE, json!({"id": id, "params": given.cloned().unwrap_or(Value::Null)}));
            }
            open_generate(app, &plugin, None, &Map::new())?;
            return Ok(Value::Null);
        }
        Kind::Effect => return Err(format!("{} is a live effect (Effect › Plug-ins)", m.name)),
        Kind::Exporter => return Err(format!("{} is an exporter (File › Export › Export As…)", m.name)),
        Kind::Importer => return Err(format!("{} is an importer (File › Open With)", m.name)),
        Kind::Panel => return Err(format!("{} is a panel (Window › Plug-ins)", m.name)),
        Kind::Tool => return Err(format!("{} is a tool (the Tools panel's All Tools drawer)", m.name)),
    }
    let given = p.get("params").filter(|v| v.as_object().is_some_and(|o| !o.is_empty()));
    if m.params.is_empty() || given.is_some() {
        return run(app, &plugin, json!({"id": id, "params": given.cloned().unwrap_or(Value::Null)}));
    }
    let values = remembered(app, id).map(|(_, params)| params).unwrap_or_else(|| declared_defaults(m));
    open_filter(app, &plugin, m.clone(), None, m.name.trim_end_matches('…').to_string(), values)?;
    Ok(Value::Null)
}

/// Opens the dialog of filter `plugin`, or of its command `command`, with `m` the manifest it runs
/// with, headed `heading`: the rows at `values`, with a live Preview for a light filter without file
/// rows. Where filters run in workers (the web build) the dialog has no Preview: a preview would run
/// the plug-in on the page. A command's dialog runs on its objects when given, and only on its document
/// ([`FilterTarget`]).
fn open_filter(
    app: &mut VectorcraftApp,
    plugin: &Plugin,
    m: Manifest,
    target: Option<FilterTarget>,
    heading: String,
    values: Map<String, Value>,
) -> Result<(), String> {
    let use_selection = target.as_ref().is_some_and(|target| target.command.is_none());
    let (command, ids, doc) = match target {
        Some(target) => (target.command, target.ids, Some(target.doc)),
        None => (None, None, app.session.active().filter(|_| !m.input_scope.is_selection()).map(|state| state.uid)),
    };
    let own = plugin.manifest();
    let heavy = own.budget == Budget::Heavy;
    let files = FileRows::new(plugin, &m);
    let light = !heavy && files.is_none() && !crate::plugin_runs::in_workers(app);
    let look = Look {
        plugin: plugin.id().to_string(),
        command: command.clone(),
        title: heading.clone(),
        description: own.description.clone(),
        previews: light,
        note: heavy,
        ok: None,
    };
    let instance = command.as_deref().unwrap_or(plugin.id()).to_string();
    let (id, params, presets) = open_hosted(app, KIND, &instance, m, values, look)?;
    let kind = Opened::Filter {
        plugin: plugin.id().to_string(),
        command,
        label: heading,
        preview: Default::default(),
        light,
        previewing: light,
        refused: false,
        params,
        ids,
        use_selection,
        doc,
        files,
    };
    app.plugin_dialog = Some(PluginDialog { id, kind, presets });
    Ok(())
}

struct FilterTarget {
    command: Option<String>,
    ids: Option<Value>,
    doc: u64,
}

/// Opens the dialog of plug-in command `id` (`plugin.<plug-in id>.<command id>`), given no params
/// or only `ids` (a context menu's objects), when it has parameters and a document is open: its
/// rows at their defaults with a live Preview, and OK keeps the run on those objects as one undo
/// step. The dialog runs only on the document that was active when it opened. False for any other
/// command or params, which then run as they were given. A dialog that fails to open says why in
/// the status bar.
pub fn open_command(app: &mut VectorcraftApp, id: &str, p: &Value) -> bool {
    match try_open_command(app, id, p) {
        Some(Err(e)) => app.status(e),
        Some(Ok(())) => {}
        None => return false,
    }
    true
}

/// [`open_command`] for the control protocol (`ui.paramDialog`, `ui.menu.invoke`): `None` for a
/// command or params that open no dialog, else whether the dialog opened.
pub fn try_open_command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<(), String>> {
    if !p.is_null() && !p.as_object().is_some_and(|fields| fields.keys().all(|key| key == "ids")) {
        return None;
    }
    let (plugin, c) = vectorcraft_engine::cmd::plugin::command_of(id)?;
    let m = plugin.manifest().for_command(&c);
    let selection_dialog = !c.params.is_empty() && m.input_scope.is_selection() && p.get("ids").is_some_and(Value::is_null);
    if !selection_dialog && let Err(error) = vectorcraft_engine::cmd::plugin::validate_filter_ids(p, id) {
        return Some(Err(error.to_string()));
    }
    let doc = app.session.active().map(|st| st.uid).filter(|_| !c.params.is_empty())?;
    let ids = p.get("ids").filter(|_| !selection_dialog).cloned();
    let defaults = declared_defaults(&m);
    let run = FilterTarget { command: Some(id.to_string()), ids, doc };
    Some(open_filter(app, &plugin, m, Some(run), c.shown_label().to_string(), defaults))
}

/// Does filter `m` run in the background ([`crate::plugin_runs`]) rather than on the UI thread? A
/// heavy one does, and so does a light one that reports its progress (the `progress` permission)
/// unless it calls commands, which run only in the session.
fn in_background(m: &Manifest) -> bool {
    m.budget == Budget::Heavy || (m.permissions().contains(&permissions::Permission::Progress) && m.command_allowlist.is_empty())
}

/// Runs filter `plugin` with `plugin.run`'s params `p`: at once, or in the background
/// ([`in_background`]). Where filters run in workers (the web build), every run does.
fn run(app: &mut VectorcraftApp, plugin: &Plugin, p: Value) -> Result<Value, String> {
    match in_background(plugin.manifest()) || crate::plugin_runs::in_workers(app) {
        false => app.run(CMD, p),
        true => crate::plugin_runs::start(app, p),
    }
}

/// The key of a generator's parameters dialog: for new generated art, or for drawing a generated
/// art object again.
pub const GENERATE_KIND: &str = "pluginGenerate";

const GENERATE: &str = "plugin.generate";

/// Object › Plug-ins › Edit Generated Art…, and the UI command it runs.
pub const EDIT_GENERATED: &str = "Edit Generated Art…";
pub const EDIT_COMMAND: &str = "ui.editGeneratedArt";

/// The generated art object an Edit Generated Art… dialog draws again: its id, and the
/// [`uid`](vectorcraft_engine::DocState::uid) of the document it is in.
pub(crate) struct EditTarget {
    object: Value,
    doc: Option<u64>,
}

/// OK's error when the document of an Edit Generated Art… dialog is no longer the active one.
const EDIT_DOC_GONE: &str = "the document it was prepared for is no longer active";

/// Opens the dialog of generator `plugin`: its rows at the parameters `values` holds, else at their
/// defaults, for new generated art, or for drawing the object of `edit` again.
fn open_generate(app: &mut VectorcraftApp, plugin: &Plugin, edit: Option<EditTarget>, values: &Map<String, Value>) -> Result<(), String> {
    let m = plugin.manifest();
    let look = Look {
        plugin: plugin.id().to_string(),
        command: None,
        title: m.name.trim_end_matches('…').to_string(),
        description: m.description.clone(),
        previews: false,
        note: false,
        ok: None,
    };
    let mut rows = vectorcraft_plugins::generate::resolve_over(plugin, values, &Value::Null).map_err(|error| error.to_string())?;
    rows.extend(declared_defaults(m).into_iter().filter(|(key, _)| values.get(key).is_none_or(Value::is_null)));
    let (id, params, presets) = open_hosted(app, GENERATE_KIND, plugin.id(), m.clone(), rows, look)?;
    let kind = Opened::Generate { plugin: plugin.id().to_string(), serial: plugin.serial(), edit, params };
    app.plugin_dialog = Some(PluginDialog { id, kind, presets });
    Ok(())
}

/// The dialog key of a tool's parameters.
pub const TOOL_KIND: &str = "pluginTool";

/// The values that the dialog of a tool opens on: its `options`, or the defaults of `manifest` without them. A color that
/// equals the default is the hex code that the manifest declares for it. The options are resolved colors, so that is also
/// so for a color that was set to the same numbers.
fn tool_dialog_values(manifest: &Manifest, options: Option<&Map<String, Value>>) -> Map<String, Value> {
    let Some(mut values) = options.cloned() else { return declared_defaults(manifest) };
    for (key, param) in &manifest.params {
        if let ParamSpec::Color { default } = &param.spec
            && default.is_string()
            && values.get(key) == Some(&param.spec.default_value())
        {
            values.insert(key.clone(), default.clone());
        }
    }
    values
}

/// Opens the dialog of `tool`, a plug-in's tool, with the parameters it has now. OK keeps them for
/// its next gesture and for when it is chosen again. Reset puts the plug-in's defaults in the fields.
pub(crate) fn open_tool(app: &mut VectorcraftApp, tool: &str) -> Result<Value, String> {
    use vectorcraft_tools::plugin_tool::{PARAMS, plugin_id};
    let plugin = vectorcraft_plugins::tool::named(plugin_id(tool).unwrap_or_default()).map_err(|e| e.to_string())?;
    let m = plugin.manifest();
    let look = Look {
        plugin: plugin.id().to_string(),
        command: None,
        title: m.name.trim_end_matches('…').to_string(),
        description: m.description.clone(),
        previews: false,
        note: false,
        ok: None,
    };
    let options = app.session.tool_options_of(tool);
    let values = tool_dialog_values(m, options.get(PARAMS).and_then(Value::as_object));
    let (id, params, presets) = open_hosted(app, TOOL_KIND, plugin.id(), m.clone(), values, look)?;
    let kind = Opened::Tool { plugin: plugin.id().to_string(), serial: plugin.serial(), tool: tool.to_string(), params };
    app.plugin_dialog = Some(PluginDialog { id, kind, presets });
    Ok(json!({ "dialog": TOOL_KIND }))
}

/// `ui.editGeneratedArt {id?}`: opens the dialog of generated art object `id` (else the one
/// selected) with the parameters it was drawn with, for the parameters its plug-in still declares.
/// An object whose plug-in isn't installed, or whose saved fields are damaged, is an error that says
/// so, and its art stays as it is.
pub fn open_edit(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let mut q = json!({});
    if let Some(id) = p.get("id").filter(|v| !v.is_null()) {
        q["id"] = id.clone();
    }
    let info = app.run("plugin.generatedInfo", q)?;
    let id = info.get("id").cloned().unwrap_or(Value::Null);
    let installed = info.get("installed") == Some(&Value::Bool(true));
    let Some(plugin) = info.get("plugin").and_then(Value::as_str).and_then(registry::get).filter(|_| installed) else {
        // The engine's error says which plug-in is missing or that the saved fields are damaged.
        return app.run("plugin.editGenerated", json!({"id": id, "params": {}}));
    };
    let saved = info.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
    let edit = EditTarget { object: id, doc: app.session.active().map(|st| st.uid) };
    open_generate(app, &plugin, Some(edit), &saved)?;
    Ok(Value::Null)
}

/// Is the selection one object, a generated art object, which Edit Generated Art… edits?
pub fn one_generated_selected(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| match st.selection.objects.as_slice() {
        [id] => st.doc.node(*id).is_some_and(|n| n.extras().generated.is_some()),
        _ => false,
    })
}

/// OK of a generator dialog: draws new generated art (`plugin.generate`), or draws the object of
/// `edit` again (`plugin.editGenerated`), as one undo step. When another document has come to the
/// front since Edit Generated Art… opened the dialog, it draws nothing and says so.
fn generate_with(app: &mut VectorcraftApp, plugin: String, edit: Option<EditTarget>, values: Map<String, Value>) -> Result<Value, String> {
    match edit {
        Some(e) if e.doc != app.session.active().map(|st| st.uid) => Err(EDIT_DOC_GONE.into()),
        Some(e) => app.run("plugin.editGenerated", json!({"id": e.object, "params": values})),
        None => app.run(GENERATE, json!({"id": plugin, "params": values})),
    }
}

/// The key of an exporter's parameters dialog, after Export As picked the file.
pub const EXPORT_KIND: &str = "pluginExport";

/// The key of an importer's parameters dialog, after Open With picked the file.
pub const IMPORT_KIND: &str = "pluginImport";

/// Export As with exporter `plugin`, which has parameters: its rows at their defaults, and
/// `export`, the export's own parameters (`format`, `path`, …), kept for Export.
pub fn open_export(app: &mut VectorcraftApp, plugin: &Plugin, export: Value) {
    let m = plugin.manifest();
    let look = Look {
        plugin: plugin.id().to_string(),
        command: None,
        title: m.name.trim_end_matches('…').to_string(),
        description: m.description.clone(),
        previews: false,
        note: false,
        ok: Some(tl!("Export")),
    };
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    match open_hosted(app, EXPORT_KIND, plugin.id(), m.clone(), declared_defaults(m), look) {
        Ok((id, params, presets)) => {
            app.plugin_dialog = Some(PluginDialog {
                id,
                kind: Opened::Export { plugin: plugin.id().to_string(), export, export_as_scope: app.export_as_scope, document, params },
                presets,
            })
        }
        Err(e) => app.status(e),
    }
}

/// Open With with importer `plugin`, which has parameters: its rows at their defaults, and
/// `open`, Open With's own parameters (`path`, `importer`, and `picked` for a file from the
/// picker, which is read off the UI thread), kept for Open.
pub fn open_import(app: &mut VectorcraftApp, plugin: &Plugin, open: Value) {
    open_import_with(app, plugin, open, None);
}

/// [`open_import`] for the file named `name` in `open` that the web's picker answered with its
/// `bytes`: Open opens those bytes with the importer.
pub fn open_import_bytes(app: &mut VectorcraftApp, plugin: &Plugin, open: Value, bytes: Arc<[u8]>) {
    open_import_with(app, plugin, open, Some(bytes));
}

fn open_import_with(app: &mut VectorcraftApp, plugin: &Plugin, open: Value, bytes: Option<Arc<[u8]>>) {
    let m = plugin.manifest();
    let look = Look {
        plugin: plugin.id().to_string(),
        command: None,
        title: m.name.trim_end_matches('…').to_string(),
        description: m.description.clone(),
        previews: false,
        note: false,
        ok: Some(tl!("Open")),
    };
    match open_hosted(app, IMPORT_KIND, plugin.id(), m.clone(), declared_defaults(m), look) {
        Ok((id, params, presets)) => {
            app.plugin_dialog = Some(PluginDialog { id, kind: Opened::Import { plugin: plugin.id().to_string(), open, bytes, params }, presets })
        }
        Err(e) => app.status(e),
    }
}

/// Writes the file with the export's parameters and the plug-in's, as `params`, of `document`, the
/// drawing the dialog opened on, which is made active again first. A drawing closed or reverted
/// since is not exported, and the status bar says why.
fn export_with(app: &mut VectorcraftApp, export: Value, document: Option<(u64, u64)>, values: Map<String, Value>) -> Result<Value, String> {
    if let Some((uid, reverts)) = document {
        let closed = tl!("The drawing was closed while its export options were open");
        let reverted = tl!("The drawing was reverted while its export options were open");
        if !crate::file_asks::back_to(app, uid, Some(reverts), closed, reverted) {
            return Ok(Value::Null);
        }
    }
    let mut p = Some(export).filter(Value::is_object).ok_or("no format to export to")?;
    p["params"] = Value::Object(values);
    let format = p.get("format").and_then(Value::as_str).map(str::to_string);
    let path = p.get("path").and_then(Value::as_str).map(str::to_string);
    crate::io::export(app, format.as_deref(), path, &p)
}

/// Opens the file with Open With's parameters and the plug-in's, as `params`: `bytes`, the file
/// the web's picker answered, when it is given.
fn import_with(app: &mut VectorcraftApp, open: Value, bytes: Option<Arc<[u8]>>, values: Map<String, Value>) -> Result<Value, String> {
    let mut p = Some(open).filter(Value::is_object).ok_or("no file to open")?;
    p["params"] = Value::Object(values);
    if let Some(bytes) = bytes {
        let name = p.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        return crate::io::import_bytes(app, &p, &name, bytes);
    }
    let picked = p["picked"] == true;
    crate::io::open_with_on(app, &p, picked && crate::opening::available())
}

/// OK of a filter dialog: a filter keeps its previewed run as one undo step; a heavy one, which has
/// no preview, and a light one that runs in the background ([`in_background`]) with Preview off or a
/// failed preview, start in the background ([`run`]). On the web a person's confirmation starts
/// the filter or command in a worker. Control confirmation runs a command on the page. A preview
/// still shown when Preview was just turned off, or one that failed, is
/// rolled back first. A command's dialog answered while another document is the active one changes
/// no document.
fn confirm_filter(app: &mut VectorcraftApp, kind: &mut Opened, values: Map<String, Value>) -> Result<Value, String> {
    if kind.elsewhere(app) {
        return Err(FILTER_DOCUMENT_CHANGED.into());
    }
    let Opened::Filter { plugin, command: own, preview, light, previewing, refused, ids, use_selection, .. } = kind else {
        return Ok(Value::Null);
    };
    let preview = std::mem::take(preview);
    let (cmd, p) = command(plugin, own.as_deref(), ids.as_ref(), values, *use_selection);
    let kept = *light && *previewing && app.session.in_interaction() && !*refused;
    match registry::get(plugin) {
        // On the web, with no Preview, the filter or its command always runs in a worker; a command
        // automation confirmed runs on the page and returns its result, as `routes` runs it.
        Some(found) if crate::plugin_runs::in_workers(app) && !(own.is_some() && app.automation_asked()) => {
            preview.cancel(app);
            match own {
                None => run(app, &found, p),
                Some(_) => crate::plugin_runs::start_command(app, &cmd, p),
            }
        }
        Some(found) if own.is_none() && in_background(found.manifest()) && !kept => {
            preview.cancel(app);
            run(app, &found, p)
        }
        _ => {
            let r = preview.commit(app, &cmd, p.clone());
            // A kept preview commits without running `plugin.run` again ([`after_command`]); for
            // the filter's own run, `p` is `plugin.run`'s `{id, params}`.
            if r.is_ok() && own.is_none() {
                record(app, &p);
            }
            r
        }
    }
}

/// [`confirm_filter`] with the files chosen in the dialog, which are for this run only.
fn confirm_with_files(app: &mut VectorcraftApp, kind: &mut Opened, mut values: Map<String, Value>) -> Result<Value, String> {
    if let Opened::Filter { command, files: Some(rows), .. } = kind
        && let Some(files) = rows.for_run(app, &mut values)?
    {
        app.session.hand_plugin_files(command.as_deref().unwrap_or(CMD), files);
    }
    let r = confirm_filter(app, kind, values);
    app.session.clear_plugin_files();
    r
}

/// The answers `values` of a generator's or tool's dialog, opened for the installation `serial` of
/// plug-in `id`, as it takes them now. When it was installed again since, they are the parameters
/// its manifest still declares, brought into range, and the default for a value it no longer takes.
/// The `saved` parameters of the generated art object being edited are answers too, for those the
/// dialog has no row for.
fn still_taken(id: &str, serial: u64, saved: Map<String, Value>, values: Map<String, Value>) -> Map<String, Value> {
    let Some(plugin) = registry::get(id).filter(|p| p.serial() != serial) else { return values };
    let mut answers = saved;
    answers.extend(values);
    let m = plugin.manifest();
    let mut defaults = m.defaults();
    let taken = |(k, v): (String, Value)| {
        let v = match m.resolve_params(&Value::Object(Map::from_iter([(k.clone(), v)]))) {
            Ok(mut resolved) => resolved.remove(&k),
            Err(_) => defaults.remove(&k),
        };
        v.map(|v| (k, v))
    };
    answers.into_iter().filter_map(taken).collect()
}

/// Once per frame, after the shell pass: the plug-in install answer, then the open plug-in dialog,
/// which previews with its values, closes when its plug-in is gone, and acts on its answer.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    pump_install(app);
    pump_dialog(app, ctx);
}

fn pump_dialog(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut open) = app.plugin_dialog.take() else { return };
    let Some(dialogs) = app.dialogs() else {
        app.plugin_dialog = Some(open);
        return;
    };
    let id = open.id;
    let params = Arc::clone(open.kind.params());
    let live = dialogs.with(|host| {
        let d = host.get_mut_by_id::<HostedParamDialog>(id)?;
        let outdated = open.presets.outdated(d);
        Some((d.take_help_link(), d.is_previewing(), dialog_values(&params, d.fields()), d.take_preset_events(), d.take_actions(), outdated))
    });
    if let Some((help, on, values, events, actions, outdated)) = live {
        if let Some(link) = help {
            form::open_help(app, &link);
        }
        let refresh_presets = !events.is_empty() || outdated;
        let mut created = None;
        for event in events {
            let name = match &event {
                NamedPresetEvent::Create { name, .. } => Some(name.trim().to_owned()),
                _ => None,
            };
            match open.presets.edit(&mut app.ui.plugin_presets, event, &values) {
                Ok(()) => created = name.or(created),
                Err(error) => app.status(error),
            }
        }
        // A command's dialog closes once its command is gone, or once another document is the
        // active one, whose edit in progress it leaves alone.
        let elsewhere = open.kind.elsewhere(app);
        if open.kind.gone() || elsewhere {
            if elsewhere {
                app.status(FILTER_DOCUMENT_CHANGED.to_string());
            }
            dialogs.with(|host| host.cancel_by_id(ctx, id));
            open.kind.roll_back(app);
            return;
        }
        if refresh_presets {
            dialogs.with(|host| {
                // A saved color has 8 bits a channel, so the dialog takes the new preset's values to show its name.
                if let Some(name) = created {
                    if let Some(dialog) = host.get_mut_by_id::<HostedParamDialog>(id) {
                        open.presets.show(&app.ui.plugin_presets, &params, dialog, Some(&name));
                    }
                    let _ = host.set_json_field(ctx, id, "preset", json!(name));
                }
                if let Some(dialog) = host.get_mut_by_id::<HostedParamDialog>(id) {
                    open.presets.show(&app.ui.plugin_presets, &params, dialog, None);
                }
            });
        }
        if let Opened::Filter { files: Some(files), .. } = &mut open.kind {
            files.follow(app, id, &values);
            files.act(app, id, &actions);
        }
        let held = dialogs.with(|host| host.held_state_with_open_serial(id));
        if matches!(held, Some((_, Some(HeldOk::Accepted)))) {
            app.plugin_dialog = Some(open);
            return;
        }
        let answer = dialogs.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).and_then(HoldsOk::take_ok));
        if let Some(answer) = answer {
            if let Opened::Filter { previewing, .. } = &mut open.kind {
                *previewing = on;
            }
            let values = dialog_values(&params, &answer.fields);
            let from_control = held.is_some_and(|(serial, _)| app.held_confirms.iter().any(|confirm| confirm.confirms((id, serial))));
            let result = if from_control {
                app.with_control_origin(|app| confirm_with_files(app, &mut open.kind, values)).and_then(std::convert::identity)
            } else {
                confirm_with_files(app, &mut open.kind, values)
            };
            let verdict = result.map(|_| ()).map_err(Into::into);
            dialogs.with(|host| {
                if let Some(dialog) = host.get_mut_by_id::<HostedParamDialog>(id) {
                    dialog.answer_ok(verdict);
                }
            });
            app.plugin_dialog = Some(open);
            return;
        }
        if let Opened::Filter { plugin, command: own, label, preview, previewing, refused, light, ids, use_selection, .. } = &mut open.kind {
            *previewing = on;
            if *light {
                let (cmd, p) = command(plugin, own.as_deref(), ids.as_ref(), values, *use_selection);
                if let Some(answer) = preview.run(app, on, label, &cmd, &p) {
                    *refused = answer.is_err();
                }
            }
        }
        app.plugin_dialog = Some(open);
        return;
    }
    // The dialog is closed: answered, or cancelled from outside.
    let answer = dialogs.with(|host| host.take_by_id::<HostedParamDialog>(id));
    let Some(DialogResult::Ok(result)) = answer else {
        open.kind.roll_back(app);
        return;
    };
    let values = dialog_values(&params, &result.fields);
    // The dialog is already closed, so a failure goes to the status line.
    let done = match open.kind {
        // Its OK was held, and has already run.
        Opened::Filter { command: Some(_), .. } | Opened::Filter { files: Some(_), .. } => Ok(Value::Null),
        Opened::Filter { .. } => confirm_filter(app, &mut open.kind, values),
        Opened::Generate { plugin, serial, edit, .. } => {
            let info = edit.as_ref().and_then(|e| app.run("plugin.generatedInfo", json!({"id": e.object})).ok());
            let saved = info.and_then(|info| info.get("params")?.as_object().cloned()).unwrap_or_default();
            let values = still_taken(&plugin, serial, saved, values);
            generate_with(app, plugin, edit, values)
        }
        Opened::Export { export, export_as_scope, document, .. } => {
            super::export_as::scoped(app, export_as_scope, |app| export_with(app, export, document, values))
        }
        Opened::Import { open, bytes, .. } => import_with(app, open, bytes, values),
        Opened::Tool { plugin, serial, tool, .. } => {
            let values = Value::Object(still_taken(&plugin, serial, Map::new(), values));
            let values = Map::from_iter([(vectorcraft_tools::plugin_tool::PARAMS.to_string(), values)]);
            super::tool_options::set_options(app, &tool, values).map(|()| Value::Null)
        }
    };
    if let Err(e) = done {
        app.status(e);
    }
}

/// The key of the approval of a plug-in install: the prompt's, and what [`ask_install`] answers.
pub const INSTALL_KIND: &str = "pluginInstall";

/// Who asked for a plug-in install, fixed when the request is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallOrigin {
    /// The person at the keyboard: Install Plug-in…, File › Open or a drop.
    Person,
    /// A control or MCP request, a frame of synthetic input, or a file dialog that one of them
    /// opened ([`VectorcraftApp::automation_asked`]): nothing in the dialog installs it, and the
    /// person starts Install Plug-in… to install it.
    Automation,
}

/// What [`ask_install`] answers, as `approval`, for a question automation asked: the person has to
/// start Install Plug-in… to install the module.
pub(crate) const PERSON_MUST_START_INSTALL: &str = "personMustStartInstall";

/// A plug-in install waiting for a person's answer.
pub(crate) struct PendingInstall {
    /// The question and the lines under it, in the UI language.
    pub message: String,
    pub detail: String,
    /// `plugin.install`'s params for OK.
    pub params: Value,
    /// What OK approves: the module the question is about.
    pub approval: InstallApproval,
    /// Who asked; a question automation asked has no OK that installs.
    pub origin: InstallOrigin,
    /// The question shown for it, once [`ask_install`] opened it: only its answer counts.
    pub question: Option<DialogId>,
}

/// How long, in seconds, the approval's question stays on screen in the focused window, on every
/// frame and unchanged, before its OK takes a click, Enter or Space.
pub(crate) const APPROVAL_DELAY: f64 = 0.5;

/// What the approval says when automation asked for the install.
fn automation_asked_note() -> &'static str {
    tl!("Automation asked to install this plug-in. To install it, choose Object › Plug-ins › Install Plug-in… yourself.")
}

/// The approval of a plug-in install: the question, the lines under it, OK, which waits
/// [`APPROVAL_DELAY`] ([`FooterButton::armed_after`]), and Cancel, which never waits. When automation
/// asked, a note says so and OK stays disabled. It takes no programmatic OK and sets no fields.
pub(crate) struct InstallPrompt {
    /// A new id for every question, so the OK's arming starts over for each.
    id: DialogId,
    message: String,
    detail: String,
    automated: bool,
    /// Automation's injected input pressed OK since [`pump_install`] last looked: the question stays open.
    refused: bool,
}

impl InstallPrompt {
    fn new(pending: &PendingInstall) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        InstallPrompt {
            id: dialog_id((INSTALL_KIND, SERIAL.fetch_add(1, Ordering::Relaxed))),
            message: pending.message.clone(),
            detail: pending.detail.clone(),
            automated: pending.origin == InstallOrigin::Automation,
            refused: false,
        }
    }
}

impl StackDialog for InstallPrompt {
    type Result = ();

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(INSTALL_KIND)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let mut prompt = Prompt::new(tl!("Install Plug-in"), self.message.clone()).paragraph(self.detail.clone());
        if self.automated {
            prompt = prompt.paragraph(automation_asked_note());
        }
        // An OK pressed by the pass's injected input is refused and leaves the question open.
        let injected = WindowHost::of(ui.ctx()).injected_pass();
        // `Other`: Enter answers only an accepting or destructive answer, and OK must not take it unfocused.
        let shown = prompt
            .answers([
                FooterButton::new(tl!("OK"), DialogRole::Other).enabled(!self.automated).armed_after(APPROVAL_DELAY).stays_open(injected),
                FooterButton::new(tl!("Cancel"), DialogRole::Cancel),
            ])
            .show(ui);
        match shown.picked {
            Some(0) if injected => {
                self.refused = true;
                None
            }
            Some(0) => Some(DialogResult::Ok(())),
            Some(1) => Some(DialogResult::Cancel),
            _ => None,
        }
    }
}

/// Asks a person whether to install what `pending` describes, its question not yet shown, even when
/// it reads as the one it replaces. → `{pending}`, and `approval: "personMustStartInstall"` when
/// automation asked.
pub(crate) fn ask_install(app: &mut VectorcraftApp, mut pending: PendingInstall) -> Value {
    let prompt = InstallPrompt::new(&pending);
    let automated = prompt.automated;
    pending.question = Some(prompt.id);
    app.pending_plugin_install = Some(pending);
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.open(prompt));
    }
    if automated {
        return json!({ "pending": INSTALL_KIND, "approval": PERSON_MUST_START_INSTALL });
    }
    json!({ "pending": INSTALL_KIND })
}

/// What the status line says when automation pressed the approval's OK.
const REFUSED: &str = "Only the person at the keyboard can approve installing a plug-in";

/// The answer to the install question: Cancel drops it; OK installs the module the question showed,
/// when a person pressed it. An OK automation's input pressed leaves the question open and says why.
fn pump_install(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let question = app.pending_plugin_install.as_ref().and_then(|p| p.question);
    let (answer, refused) = dialogs.with(|host| {
        let refused = question.and_then(|id| host.get_mut_by_id::<InstallPrompt>(id)).is_some_and(|p| std::mem::take(&mut p.refused));
        let answer = question.and_then(|id| host.take_by_id::<InstallPrompt>(id));
        // A question a newer one replaced was answered Cancel: that answer is not the pending install's.
        while host.take::<InstallPrompt>().is_some() {}
        (answer, refused)
    });
    if refused {
        app.status(REFUSED.to_string());
    }
    let Some(answer) = answer else { return };
    match answer.ok() {
        Some(()) => approve(app),
        None => app.pending_plugin_install = None,
    }
}

/// A person's OK of the install question. A question automation asked has no OK that installs, and
/// a control request can't press one: either asks again, a new question that waits its delay.
fn approve(app: &mut VectorcraftApp) {
    let Some(pending) = app.pending_plugin_install.take() else { return };
    if pending.origin == InstallOrigin::Automation {
        ask_install(app, pending);
        return;
    }
    if app.automation_is_acting() {
        app.status(REFUSED.to_string());
        ask_install(app, pending);
        return;
    }
    app.session.approve_plugin_install(pending.approval);
    let r = app.run("plugin.install", pending.params);
    app.session.clear_plugin_install_approval();
    match r {
        Ok(r) => crate::io::report_installed(app, &r),
        Err(e) => app.status(e),
    }
}

#[cfg(test)]
mod parameter_presets_tests {
    use super::*;

    #[test]
    fn saved_parameters_are_resolved_against_the_current_schema() {
        let manifest = Manifest::parse(
            br#"{"id":"test.preset","name":"Preset","kind":"filter","params":{
                "amount":{"type":"number","min":0,"max":10,"default":1},
                "mode":{"type":"choice","options":["current"],"default":"current"}
            }}"#,
        )
        .unwrap();
        let target = PresetTarget::new("plugin/test.preset".to_owned(), manifest);
        let values = json!({"amount": 20, "removed": true}).as_object().unwrap().clone();
        assert_eq!(Value::Object(target.resolved(&values).unwrap()), json!({"amount": 10.0, "mode": "current"}));
        let values = json!({"mode": "removed"}).as_object().unwrap().clone();
        assert!(target.resolved(&values).is_err());
    }

    /// The settings of two windows merge key by key, so a dialog's entry that is missing from one window's settings
    /// takes the presets of the other window with it.
    #[test]
    fn deleting_the_last_preset_keeps_the_dialogs_entry_in_the_settings() {
        let manifest = Manifest::parse(
            br#"{"id":"test.preset","name":"Preset","kind":"filter","params":{"amount":{"type":"number","min":0,"max":10,"default":1}}}"#,
        );
        let target = PresetTarget::new("plugin/test.preset".to_owned(), manifest.unwrap());
        let raw = json!({"ui": {"plugin_presets": {"plugin/test.preset": {"Fine": {"amount": 3}}}}});
        let mut settings: crate::settings::AppSettings = serde_json::from_value(raw).unwrap();
        target.edit(&mut settings.ui.plugin_presets, NamedPresetEvent::Delete("Fine".to_owned()), &Map::new()).unwrap();
        assert_eq!(serde_json::to_value(settings).unwrap()["ui"]["plugin_presets"], json!({"plugin/test.preset": {}}));
        // An edit that saves nothing adds no entry.
        let mut none = SavedPresets::new();
        target.edit(&mut none, NamedPresetEvent::Delete("Fine".to_owned()), &Map::new()).unwrap();
        assert_eq!(none, SavedPresets::new());
    }

    #[test]
    fn saved_parameters_survive_a_settings_reload_by_scope() {
        let raw = json!({"ui": {"plugin_presets": {
            "plugin/test.preset": {"Fine": {"amount": 3}},
            "command/plugin.test.preset.run": {"Fine": {"amount": 8}}
        }}});
        let settings: crate::settings::AppSettings = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(settings).unwrap()["ui"]["plugin_presets"], raw["ui"]["plugin_presets"]);
    }

    /// In a drawing whose RGB space is wider than sRGB, a color that nobody edits is written as the hex code that the
    /// plug-in declares, or as the color object that it was. An edited one is written as hex.
    #[test]
    fn an_unedited_color_is_written_as_it_is_declared_or_given() {
        let manifest = Manifest::parse(
            br##"{"id":"test.colors","name":"Colors","kind":"filter","params":{
                "tint":{"type":"color","default":"#2a7b9d"},
                "ink":{"type":"color","default":{"model":"cmyk","c":0.0,"m":1.0,"y":0.5,"k":0.25}}
            }}"##,
        )
        .unwrap();
        let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let mut values = declared_defaults(&manifest);
            let rows = form::plugin_params(&manifest, &values);
            let opening = dialog_fields(&rows, &values);
            let declared = json!({"tint": "#2a7b9d", "ink": {"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.5, "k": 0.25}});
            assert_eq!(Value::Object(dialog_values(&rows, &opening)), declared);
            assert_eq!(dialog_fields(&rows, declared.as_object().unwrap()), opening, "a preset with these values is the current one");

            let given = json!({"model": "rgb", "r": 0.5, "g": 0.25, "b": 0.125});
            values.insert("tint".into(), given.clone());
            let mut fields = dialog_fields(&rows, &values);
            assert_eq!(dialog_values(&rows, &fields)["tint"], given);
            fields.set("tint", FieldValue::Color([0.2, 0.4, 0.6]));
            assert_eq!(dialog_values(&rows, &fields)["tint"], "#336699");
        });
    }

    /// A color object that nobody edits is written as it was given when the document gets another RGB profile while the
    /// dialog is open, also when its numbers were those of its hex code as the dialog opened. A default that the plug-in
    /// declares as hex text stays that text. A preset with the same colors is the current one as the dialog opens, and under
    /// the new profile it is another color, which choosing it writes.
    #[test]
    fn an_unedited_rgb_object_is_kept_under_a_new_rgb_profile() {
        let manifest = Manifest::parse(
            br##"{"id":"test.colors","name":"Colors","kind":"filter","params":{
                "tint":{"type":"color","default":"#2a7b9d"},
                "line":{"type":"color","default":"#00ff00"}
            }}"##,
        )
        .unwrap();
        let in_space = |rgb: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
        let given = json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0});
        let preset = |rows: &[Param], tint: &str, held: &DialogFields| {
            let saved = json!({"tint": tint, "line": "#00ff00"});
            with_held_objects(rows, dialog_fields(rows, saved.as_object().unwrap()), held)
        };
        let (rows, mut fields) = cms::with_active(in_space(cms::SRGB), || {
            let mut values = declared_defaults(&manifest);
            values.insert("tint".into(), given.clone());
            let rows = form::plugin_params(&manifest, &values);
            let fields = dialog_fields(&rows, &values);
            assert_eq!(preset(&rows, "#ff0000", &fields), fields);
            assert_ne!(preset(&rows, "#fe0000", &fields), fields);
            (rows, fields)
        });
        assert_eq!(fields.color("tint"), Some([1.0, 0.0, 0.0]));
        cms::with_active(in_space(cms::DISPLAY_P3), || {
            assert_eq!(Value::Object(dialog_values(&rows, &fields)), json!({"tint": given, "line": "#00ff00"}));
            assert_eq!(dialog_values(&rows, &preset(&rows, "#ff0000", &fields))["tint"], "#ff0000");
            fields.set("tint", FieldValue::Color([0.2, 0.4, 0.6]));
            assert_eq!(dialog_values(&rows, &fields)["tint"], "#336699");
        });
    }

    /// A chosen preset that changes another field writes its hex code under a new profile, also when the dialog held a
    /// color object that was the same color as it opened, and also when the preset had the opening values and the other
    /// field was edited before it was chosen, earlier or in the same request.
    #[test]
    fn an_applied_preset_keeps_its_hex_when_another_field_changes() {
        let manifest = Manifest::parse(
            br##"{"id":"test.preset.tint","name":"Tint","kind":"filter","params":{
                "tint":{"type":"color","default":"#ff0000"},
                "flip":{"type":"bool","default":false}
            }}"##,
        )
        .unwrap();
        let in_space = |rgb: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
        let opening = json!({"tint": {"model":"rgb","r":1.0,"g":0.0,"b":0.0}, "flip": false});
        let rows = form::plugin_params(&manifest, opening.as_object().unwrap());
        let ctx = egui::Context::default();
        for (edited_before, in_one_request) in [(false, false), (true, false), (true, true)] {
            let preset = json!({"tint": "#ff0000", "flip": !edited_before});
            let mut target = PresetTarget::new("test.preset.tint".into(), manifest.clone());
            let dialog = cms::with_active(in_space(cms::SRGB), || {
                let fields = dialog_fields(&rows, opening.as_object().unwrap());
                let form_rows = rows.clone();
                let mut dialog = HostedParamDialog::new(&ctx, "testPresetTint", fields, move |fields| {
                    ParamDialog::new("testPresetTint", "Tint", Cow::Owned(form_rows.clone())).values(Bind::bound(fields))
                });
                let saved = SavedPresets::from([(target.key.clone(), BTreeMap::from([("Flip".into(), preset.as_object().unwrap().clone())]))]);
                target.show(&saved, &rows, &mut dialog, None);
                assert!(!target.outdated(&dialog), "listed for the values that the dialog holds");
                let current = |dialog: &HostedParamDialog| dialog.json_fields().unwrap()["preset"].clone();
                assert_eq!(current(&dialog), if edited_before { json!("Flip") } else { Value::Null }, "the preset with the opening values");
                let mut request = vec![("preset".to_owned(), json!("Flip"))];
                if in_one_request {
                    request.insert(0, ("flip".to_owned(), json!(true)));
                } else if edited_before {
                    dialog.set_json_fields(&ctx, &[("flip".into(), json!(true))]).unwrap();
                    assert!(target.outdated(&dialog), "a changed value");
                    target.show(&saved, &rows, &mut dialog, None);
                }
                dialog.set_json_fields(&ctx, &request).unwrap();
                assert_eq!(current(&dialog), "Flip", "the chosen preset");
                dialog
            });
            cms::with_active(in_space(cms::DISPLAY_P3), || {
                assert!(target.outdated(&dialog), "other profiles");
                assert_eq!(
                    Value::Object(dialog_values(&rows, dialog.fields())),
                    preset,
                    "edited before: {edited_before}, in one request: {in_one_request}"
                );
            });
        }
    }

    /// A tool's color that is the plug-in's default is written as the hex code that the plug-in declares, and another color
    /// object as it is.
    #[test]
    fn untouched_tool_hex_defaults_survive_a_working_profile_change() {
        let manifest = Manifest::parse(
            br##"{"id":"test.tool.tint","name":"Tint","kind":"tool","api":8,"permissions":["ui.tool"],"toolGroup":"rectangle","params":{
                "tint":{"type":"color","default":"#336699"},
                "accent":{"type":"color","default":"#000000"}
            }}"##,
        )
        .unwrap();
        let in_space = |rgb: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
        let accent = json!({"model":"rgb","r":1.0,"g":0.0,"b":0.0});
        let (rows, fields) = cms::with_active(in_space(cms::SRGB), || {
            let mut options = manifest.defaults();
            options.insert("accent".into(), accent.clone());
            let values = tool_dialog_values(&manifest, Some(&options));
            let rows = form::plugin_params(&manifest, &values);
            let fields = dialog_fields(&rows, &values);
            (rows, fields)
        });
        cms::with_active(in_space(cms::DISPLAY_P3), || {
            assert_eq!(Value::Object(dialog_values(&rows, &fields)), json!({"tint": "#336699", "accent": accent}));
        });
    }
}
