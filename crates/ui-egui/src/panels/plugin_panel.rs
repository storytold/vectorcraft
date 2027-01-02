//! Panel plug-ins' panels (`"kind": "panel"`, docs/plugins.md › Panels): each installed panel
//! plug-in has a panel of its own, `plugin:<plug-in id>` ([`panel_id`]), that floats, tabs, docks
//! and closes as any panel of the shared docking system. Window › Plug-ins lists them as the Window
//! menu lists the other panels: an item shows its panel, checked while it shows, or hides it
//! (`window.panel {panel, toggle: true}`). `window.pluginPanel {id}` shows one and leaves it be when
//! it shows.
//!
//! The panel draws what the plug-in answered last (`plugin.panelEvent`): its `items`, top to
//! bottom ([`Fields::item`]), with the framework's components. An item of a type this host doesn't
//! know is left out. Closed or hidden, the panel forgets that answer ([`tidy`]). Drawn for the first
//! time since it opened, the panel asks the plug-in what it shows (an `open` event); a button
//! clicked, a checkbox or dropdown changed, a field's text or number committed and a file picked
//! with a file field ([`pick_file`]) are events too, sent with the values of all the panel's fields,
//! and the answer is drawn from then on. A plug-in that asks for automatic events (`panelEvents`)
//! is also sent them when the selection, document content or interface theme changes while its panel shows ([`automatic_event`]). A
//! failed event leaves the panel as it was and says why under it. Plug-in text is shown as it is,
//! never translated.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft::behavior::Mixed;
use craft::host::{PickKind, PickRequest, Picked};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, SliderField, SliderFieldLayout};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::Notice;
use craft::ui::pickers::Select;
use craft::ui::sections::Section;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, TextField};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_plugins::panel::MAX_FILE;
use vectorcraft_plugins::{Kind, PanelEvent, Plugin, registry};
use vectorcraft_ui_dialogs::range_note::note_range;

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};
use crate::i18n::LangExt as _;
use crate::menus::{Node, named, placeholder};
use crate::state::UiState;

/// What every plug-in panel's id starts with.
pub const PREFIX: &str = "plugin:";

/// Window › Plug-ins while no panel plug-in is installed.
pub const NO_PANELS: &str = "No panel plug-ins installed";

/// Most items one panel draws, rows' and groups' included.
const MAX_ITEMS: usize = vectorcraft_plugins::panel::MAX_ITEMS;

/// How deep rows and groups nest.
const MAX_DEPTH: usize = vectorcraft_plugins::panel::MAX_DEPTH;

/// The shortest time between automatic events to one panel, in seconds.
const SELECTION_INTERVAL: f64 = 0.25;

/// What the interface draws, including contrast. Only the light/dark bit leaves the host.
type PanelTheme = (craft::theme::ThemeId, craft::theme::ModeChoice, Option<craft::theme::Rgba>, bool);

fn theme_key(app: &VectorcraftApp) -> PanelTheme {
    let prefs = &app.session.prefs;
    let (id, mode, accent) = crate::theme::root_theme(prefs);
    (id, mode, accent, crate::theme::high_contrast(prefs, app.ui_ctx.as_ref()))
}

/// What a plug-in's panel shows.
#[derive(Clone, Debug, Default)]
pub struct PluginPanel {
    /// The `panel` the plug-in answered last (`null` until it answered).
    pub panel: Value,
    /// The fields' values, by field id: as the plug-in last gave them, then as they were set.
    pub values: Map<String, Value>,
    /// Whether each group is open, by its id (its label when it has none), once it was folded or
    /// unfolded; a group not in it is as its item's `open` says.
    pub groups: BTreeMap<String, bool>,
    /// Why the last event failed.
    pub error: Option<String>,
    /// The selection the plug-in was given with its last manual or selection event ([`selection_key`]).
    pub seen: Option<u64>,
    /// The active document at the last manual or document event, for subscribed panels.
    pub content: Option<(u64, Arc<vectorcraft_doc::Document>)>,
    /// The last interface theme supplied or observed by this panel.
    theme: Option<PanelTheme>,
    /// The last automatic event, to rotate among pending subscriptions.
    pub last_auto: Option<PanelEvent>,
    /// When it was last sent an automatic event (egui's input time, in seconds).
    pub selection_at: Option<f64>,
    /// The installation of the plug-in that answered ([`Plugin::serial`]).
    pub serial: u64,
    /// Whether its `open` event failed while a plug-in run held the documents: it is sent again
    /// once the run ends ([`show`]).
    pub retry_open: bool,
}

/// The id of plug-in `plugin`'s panel (`plugin:org.example.shapes`).
pub fn panel_id(plugin: &str) -> String {
    format!("{PREFIX}{plugin}")
}

/// The plug-in id of plug-in panel `panel`.
pub(crate) fn parse(panel: &str) -> Option<&str> {
    let id = panel.strip_prefix(PREFIX)?;
    let valid = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    valid.then_some(id)
}

/// The installed panel plug-in `id`.
fn installed(id: &str) -> Option<Arc<Plugin>> {
    registry::get(id).filter(|p| p.manifest().kind == Kind::Panel)
}

/// The plug-in's name as a menu or tab shows it: in the UI language from its translations.
fn name(p: &Plugin) -> String {
    p.manifest().shown_name(crate::i18n::current().code()).trim_end_matches('…').to_string()
}

/// Plug-in panel `panel`'s tab label: its plug-in's name, else its id once the plug-in is gone.
pub(crate) fn tab_label(panel: &str) -> Option<String> {
    let id = parse(panel)?;
    Some(installed(id).map_or_else(|| id.to_string(), |p| name(&p)))
}

/// Window › Plug-ins: the installed panel plug-ins, each an item that shows or hides its panel as
/// the Window menu's other panel items do, or a disabled row while none is installed.
pub fn window_menu() -> Vec<Node> {
    let items: Vec<Node> = registry::list()
        .iter()
        .filter(|p| p.manifest().kind == Kind::Panel)
        .map(|p| named(name(p), "window.panel", json!({ "panel": panel_id(p.id()), "toggle": true })))
        .collect();
    if items.is_empty() { vec![placeholder(NO_PANELS)] } else { items }
}

/// The open plug-in panels.
fn open_panels(ui: &UiState) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for p in crate::panel_docking::layout_of(ui).panels() {
        if p.starts_with(PREFIX) && !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// `window.pluginPanel {id}`: show panel plug-in `id`'s panel as `window.panel` does (floating the
/// first time, else where it was, with its group when they were hidden together; refused in
/// Presentation Mode), and leave it be when it shows. → `{open: id, panel}`
pub(crate) fn open_command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let id = p.get("id").and_then(Value::as_str).ok_or("missing `id`: a panel plug-in (see plugin.list)")?;
    check_panel_plugin(id)?;
    if app.ui.screen_mode >= 3 {
        return Err("panels can't be shown in Presentation Mode".into());
    }
    let panel = panel_id(id);
    crate::panel_docking::reveal_panel(app, &panel)?;
    Ok(json!({ "open": id, "panel": panel }))
}

/// Why plug-in `id` has no panel to show: it isn't installed, or it is no panel plug-in.
pub(crate) fn check_panel_plugin(id: &str) -> Result<(), String> {
    let plugin = registry::get(id).ok_or_else(|| format!("no plug-in `{id}` (see plugin.list)"))?;
    if plugin.manifest().kind != Kind::Panel {
        return Err(format!("`{id}` is a {}, not a panel", plugin.manifest().kind.name()));
    }
    Ok(())
}

/// Float plug-in panel `panel`.
pub(crate) fn float(app: &mut VectorcraftApp, panel: &str) -> Result<Value, String> {
    app.run("window.panel.float", json!({ "panel": panel }))
}

/// Per frame, before the panels are drawn: close the panels of plug-ins that are gone, and forget
/// what each panel that isn't open (closed, or hidden with its group) showed, so that opened again,
/// however it is, it asks its plug-in afresh. A panel behind another tab is open and remembers. A
/// panel whose plug-in was installed again since it answered forgets too, and asks the new one.
/// While plug-ins still load in the background (at launch), a panel whose plug-in isn't installed
/// yet stays open: the workspace restores it before its plug-in loads.
pub fn tidy(app: &mut VectorcraftApp) {
    let loading = app.session.plugins_loading();
    tidy_with(app, loading);
}

/// [`tidy`], with `loading` whether plug-ins still load in the background.
pub(super) fn tidy_with(app: &mut VectorcraftApp, loading: bool) {
    for panel in open_panels(&app.ui) {
        let gone = parse(&panel).is_none_or(|id| !loading && installed(id).is_none());
        if gone && let Err(e) = app.run("window.panel.close", json!({ "panel": panel })) {
            app.status(e);
        }
    }
    let open = open_panels(&app.ui);
    app.ui.plugin_panels.retain(|id, view| open.contains(&panel_id(id)) && installed(id).is_some_and(|p| p.serial() == view.serial));
}

/// Sends `event` to panel plug-in `id` with its fields' values, and keeps the answer, or why it
/// failed. The plug-in was given the selection as it was before the commands it answered with ran,
/// which it is then sent a selection event for, when it asks for them and they changed it.
fn send(app: &mut VectorcraftApp, id: &str, event: Value) {
    let values = app.ui.plugin_panels.get(id).map_or_else(|| json!({}), |p| Value::Object(p.values.clone()));
    let seen = selection_key(app);
    let plugin = installed(id);
    let serial = plugin.as_ref().map_or(0, |p| p.serial());
    let kind = event.get("type").and_then(Value::as_str);
    let manual = !matches!(kind, Some("selection" | "document" | "theme"));
    let update_selection = manual || kind == Some("selection");
    let update_content = manual || kind == Some("document");
    let theme = plugin.as_ref().filter(|p| p.manifest().panel_events.contains(&PanelEvent::Theme)).map(|_| theme_key(app));
    let content = plugin
        .as_ref()
        .filter(|p| p.manifest().panel_events.contains(&PanelEvent::Document))
        .and_then(|_| app.session.active().map(|d| (d.uid, d.doc.clone())));
    let r = app.run("plugin.panelEvent", json!({ "id": id, "event": event, "values": values }));
    let view = app.ui.plugin_panels.entry(id.to_string()).or_default();
    // Also when it failed: the same change is not sent again and again.
    // An automatic event consumes only its own subscription; another may still be pending.
    if update_selection {
        view.seen = Some(seen);
    }
    if update_content {
        view.content = content;
    }
    if matches!(kind, Some("open" | "theme")) {
        view.theme = theme;
    }
    view.serial = serial;
    match r {
        Ok(v) => {
            view.panel = v.get("panel").cloned().unwrap_or(Value::Null);
            let before = std::mem::take(&mut view.values);
            let mut budget = MAX_ITEMS;
            given_values(&view.panel, &before, &mut view.values, 0, &mut budget);
            view.error = None;
        }
        Err(e) => view.error = Some(e),
    }
}

/// Sends the events of one pass of panel plug-in `id` (a field's edit committed as a button is
/// clicked) in the order they happened, each with the values as the answer before it left them
/// ([`send`]). One that fails stops the rest: the panel then says why.
pub(super) fn send_all(app: &mut VectorcraftApp, id: &str, events: Vec<Value>) {
    for event in events {
        send(app, id, event);
        if app.ui.plugin_panels.get(id).is_none_or(|v| v.error.is_some()) {
            break;
        }
    }
}

/// What a selection event tells apart: the active document and the objects selected in it, in
/// order, with the anchors and segments picked on them (not edits to them).
fn selection_key(app: &VectorcraftApp) -> u64 {
    let mut h = DefaultHasher::new();
    match app.session.active() {
        Some(d) => (d.uid, &d.selection.objects, &d.selection.anchors, &d.selection.segments).hash(&mut h),
        None => 0u8.hash(&mut h),
    }
    h.finish()
}

/// What an edit held in a panel's slider is for: the selection ([`selection_key`]) and the active
/// artboard, which the app gives the commands that act on one.
fn edit_target(app: &VectorcraftApp) -> (u64, usize) {
    let artboards = app.session.active().map_or(0, |d| d.doc.artboards.len());
    (selection_key(app), super::artboards::selected(app, artboards))
}

/// Sends one pending automatic event, sharing the refresh interval between subscriptions.
fn automatic_event(app: &mut VectorcraftApp, ctx: &egui::Context, plugin: &Plugin) {
    if app.session.in_interaction() || ctx.text_edit_focused() {
        return;
    }
    let id = plugin.id();
    let Some(view) = app.ui.plugin_panels.get(id) else { return };
    let subscriptions = &plugin.manifest().panel_events;
    let selection = subscriptions.contains(&PanelEvent::Selection) && view.seen != Some(selection_key(app));
    let document = subscriptions.contains(&PanelEvent::Document)
        && match (&view.content, app.session.active()) {
            (Some((uid, doc)), Some(active)) => *uid != active.uid || !active.same_content(doc),
            (None, None) => false,
            _ => true,
        };
    let theme = subscriptions.contains(&PanelEvent::Theme).then(|| theme_key(app));
    let changed_theme = theme.as_ref().is_some_and(|theme| view.theme.as_ref() != Some(theme));
    let ready = [(PanelEvent::Selection, selection), (PanelEvent::Document, document), (PanelEvent::Theme, changed_theme)];
    let start = ready.iter().position(|(event, _)| Some(*event) == view.last_auto).map_or(0, |i| i + 1);
    let Some(event) = ready.iter().cycle().skip(start).take(ready.len()).find_map(|(event, ready)| ready.then_some(*event)) else { return };
    let now = ctx.input(|i| i.time);
    if let Some(wait) = view.selection_at.map(|at| at + SELECTION_INTERVAL - now).filter(|w| *w > 0.0) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        return;
    }
    if let Some(v) = app.ui.plugin_panels.get_mut(id) {
        v.selection_at = Some(now);
        v.last_auto = Some(event);
    }
    let payload = match event {
        PanelEvent::Selection => json!({ "type": "selection" }),
        PanelEvent::Document => json!({ "type": "document" }),
        PanelEvent::Theme => json!({ "type": "theme", "dark": theme.is_some_and(|t| t.1 == craft::theme::ModeChoice::Dark) }),
    };
    send(app, id, payload);
    // The panel was drawn before the answer came: drawn again, it shows it.
    ctx.request_repaint();
}

/// Takes into `values` the values of the fields of `panel` (an answer, or a row or group in it,
/// folded or not): the value the answer gives a field, else the one it had in `before`, else the
/// value the field shows without one ([`shown_default`]). A value the field can't show ([`shows`]:
/// another type, a choice it doesn't offer, any value for an `int` whose bounds hold no whole
/// number) is passed over. A `number` or `int` value, given or kept, is brought within the field's
/// current bounds ([`number_bounds`]), and an `int`'s is rounded to a whole number first and kept as
/// one. A field the answer no longer has keeps no value. Only the fields the panel draws have
/// values: those of the five field types, in rows and groups (folded or not), and none inside an
/// item of a type it doesn't draw, nor past the [`MAX_ITEMS`] the panel takes (`budget`, counted as
/// [`Fields::items`] counts them).
fn given_values(panel: &Value, before: &Map<String, Value>, values: &mut Map<String, Value>, depth: usize, budget: &mut usize) {
    let Some(items) = panel.get("items").and_then(Value::as_array) else { return };
    for item in items {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let shown = |v: &&Value| shows(item, v);
        let field = matches!(item.get("type").and_then(Value::as_str), Some("bool" | "string" | "number" | "int" | "choice"));
        if field
            && let Some(id) = item.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())
            && let Some(v) = item.get("value").filter(shown).or_else(|| before.get(id).filter(shown)).cloned().or_else(|| shown_default(item))
        {
            let v = match (item.get("type").and_then(Value::as_str), v.as_f64()) {
                (Some(kind @ ("number" | "int")), Some(n)) => {
                    let NumberBounds { min, max, .. } = number_bounds(item);
                    let int = kind == "int";
                    let fitted = (if int { n.round() } else { n }).clamp(min, max);
                    if fitted == n && (!int || v.is_i64()) {
                        v
                    } else if int {
                        json!(fitted as i64)
                    } else {
                        json!(fitted)
                    }
                }
                _ => v,
            };
            values.insert(id.to_string(), v);
        }
        if depth < MAX_DEPTH && matches!(item.get("type").and_then(Value::as_str), Some("row" | "group")) {
            given_values(item, before, values, depth + 1, budget);
        }
    }
}

/// Counts against `budget` the items of `items` and of the rows and groups in them, as
/// [`Fields::items`] would draw them: for a folded group, whose items the panel takes but doesn't
/// draw.
fn skip_items(items: &[Value], depth: usize, budget: &mut usize) {
    for item in items {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        if depth < MAX_DEPTH
            && matches!(item.get("type").and_then(Value::as_str), Some("row" | "group"))
            && let Some(inner) = item.get("items").and_then(Value::as_array)
        {
            skip_items(inner, depth + 1, budget);
        }
    }
}

/// Whether field `item` can show value `v`: a boolean for a `bool`, text for a `string`, a finite
/// number for a `number` or an `int` whose bounds hold a whole number, and one of its options for a
/// `choice`. Numeric values are accepted before rounding and clamping by [`given_values`]. No value
/// for an item of another type.
fn shows(item: &Value, v: &Value) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("bool") => v.is_boolean(),
        Some("string") => v.is_string(),
        Some("number") => v.as_f64().is_some_and(f64::is_finite),
        Some("int") => number_bounds(item).fits && v.as_f64().is_some_and(f64::is_finite),
        Some("choice") => item.get("options").and_then(Value::as_array).is_some_and(|o| v.is_string() && o.contains(v)),
        _ => false,
    }
}

/// The value field `item` shows while it has none: unchecked for a `bool`, empty for a `string`,
/// and 0 for a `number` or `int`, brought within its bounds ([`number_bounds`]). None for an `int`
/// whose bounds hold no whole number, for a `choice` (which shows none picked), and for any other
/// item.
fn shown_default(item: &Value) -> Option<Value> {
    if item.get("id").and_then(Value::as_str).is_none_or(str::is_empty) {
        return None;
    }
    match item.get("type").and_then(Value::as_str)? {
        "bool" => Some(json!(false)),
        "string" => Some(json!("")),
        "number" => {
            let b = number_bounds(item);
            Some(json!(0.0_f64.clamp(b.min, b.max)))
        }
        "int" => {
            let b = number_bounds(item);
            b.fits.then(|| json!(0.0_f64.clamp(b.min, b.max) as i64))
        }
        _ => None,
    }
}

/// The range a `number` or `int` field takes ([`number_bounds`]).
struct NumberBounds {
    min: f64,
    /// At least `min`.
    max: f64,
    /// Whether the field takes any value: false for an `int` whose bounds hold no whole number.
    fits: bool,
}

/// The bounds of `number` or `int` field `item`: its `min` and `max`, ±1e9 when one is missing.
/// An `int` takes the whole numbers within them that an `i64` holds exactly.
fn number_bounds(item: &Value) -> NumberBounds {
    /// The largest whole number an `f64` holds exactly that is no larger than `i64::MAX`.
    const LARGEST: f64 = (i64::MAX - 1023) as f64;
    let num = |k: &str| item.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    let (min, max) = (num("min").unwrap_or(-1e9), num("max").unwrap_or(1e9));
    let int = item.get("type").and_then(Value::as_str) == Some("int");
    let (min, max) = if int { (min.ceil().max(i64::MIN as f64), max.floor().min(LARGEST)) } else { (min, max.max(min)) };
    NumberBounds { min, max: max.max(min), fits: min <= max }
}

/// Plug-in panel `panel`'s contents (the dock or its floating group draws its tab).
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui, panel: &str) {
    let Some(id) = parse(panel).map(str::to_string) else { return };
    let Some(plugin) = installed(&id) else {
        Text::new(tl!("This plug-in is no longer installed.")).shade(Shade::Muted).show(ui);
        return;
    };
    // Asked what it shows when drawn for the first time since it opened, and again once a run that
    // held the documents when it was asked has ended.
    let busy = app.session.plugin_calls_open();
    let ask = app.ui.plugin_panels.get(&id).is_none_or(|v| v.retry_open && !busy);
    if ask {
        send(app, &id, json!({ "type": "open" }));
        if let Some(v) = app.ui.plugin_panels.get_mut(&id) {
            v.retry_open = busy && v.error.is_some();
        }
    }
    let Some(view) = app.ui.plugin_panels.get(&id).cloned() else { return };
    let (mut values, mut groups) = (view.values, view.groups);
    let mut events = Vec::new();
    let (mut pick, mut range) = (None, None);
    let mut budget = MAX_ITEMS;
    let can_pick = file_asks::can(app, PickKind::Open);
    let target = edit_target(app);
    // Items taller than the panel scroll, the error under them included.
    Stack::new().id_salt((panel, "scroll")).fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
        if let Some(items) = view.panel.get("items").and_then(Value::as_array) {
            let mut f = Fields {
                panel: &id,
                serial: plugin.serial(),
                target,
                values: &mut values,
                groups: &mut groups,
                events: &mut events,
                pick: &mut pick,
                can_pick,
                budget: &mut budget,
                range: &mut range,
            };
            f.items(ui, items, 0);
        }
        if let Some(e) = &view.error {
            Notice::new(Tone::Bad, e.clone()).show(ui);
        }
    });
    if let Some(v) = app.ui.plugin_panels.get_mut(&id) {
        (v.values, v.groups) = (values, groups);
    }
    // The answers came after the panel was drawn: drawn again, it shows them.
    if !events.is_empty() {
        ui.ctx().request_repaint();
    }
    let status_sets = app.ui.status_sets;
    send_all(app, &id, events);
    if let Some((target, extensions)) = pick {
        pick_file(app, &id, target, extensions);
    }
    if !plugin.manifest().panel_events.is_empty() {
        automatic_event(app, ui.ctx(), &plugin);
    }
    // The plug-in can answer with another value than the limit the field was set to.
    let holds = |at: &AtLimit| {
        let view = app.ui.plugin_panels.get(&id).filter(|view| view.error.is_none());
        view.and_then(|view| view.values.get(&at.field)).and_then(Value::as_f64) == Some(at.value)
    };
    if let Some(at) = range.filter(holds) {
        // The message of a command that the plug-in ran stays after the range.
        if app.ui.status_sets == status_sets { app.status(at.message) } else { app.status_first(at.message) }
    }
}

/// File field `target` of panel plug-in `id` clicked: an open dialog for files with `extensions`
/// (any file without them), and the file picked sent as a `file` event with its name and bytes,
/// never its folder. A file that can't be read, or is larger than a panel takes, sends nothing and
/// is said under the panel. A file picked after the plug-in was installed again sends nothing.
fn pick_file(app: &mut VectorcraftApp, id: &str, target: String, extensions: Vec<String>) {
    let id = id.to_string();
    let exts: Vec<&str> = extensions.iter().map(String::as_str).collect();
    let mut request = PickRequest::open("plugin-panel");
    if !exts.is_empty() {
        request = request.filter(exts.join(", ").to_uppercase(), &exts);
    }
    let owner = if app.session.active().is_some() { Owner::Document } else { Owner::Free };
    // A file picked for this installation of the plug-in never goes to one installed in its place
    // while the dialog was open.
    let serial = installed(&id).map(|p| p.serial());
    let asker = id.clone();
    let current = move |_: &VectorcraftApp| installed(&asker).map(|p| p.serial()) == serial;
    file_asks::ask_while(app, request, owner, current, move |app, picked| {
        match read_picked(app, picked)? {
            Ok((name, bytes)) => {
                let event = json!({ "type": "file", "target": target, "name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes) });
                send(app, &id, event);
            }
            Err(e) => app.ui.plugin_panels.entry(id).or_default().error = Some(e),
        }
        Ok(Value::Null)
    });
}

// The message below names the size.
const _: () = assert!(MAX_FILE == 4 << 20);

/// The name, without its folder, and the bytes of the file `picked` for a panel: as the browser
/// read it, or read from its path, at most [`MAX_FILE`] bytes. `Err` when the pick was cancelled;
/// `Ok(Err)` says why a file can't be sent.
fn read_picked(app: &VectorcraftApp, picked: Picked) -> Result<Result<(String, Vec<u8>), String>, String> {
    let (name, bytes) = match picked {
        Picked::Failed(error) => return Ok(Err(error)),
        Picked::Cancelled => return Err("cancelled".to_string()),
        Picked::Contents(files) => files.into_iter().next().ok_or("cancelled")?,
        picked => {
            let path = picked.first_path().ok_or("cancelled")?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = path.to_string_lossy();
            let read = match (&app.services.read_head, &app.services.read) {
                (Some(read), _) => read(&path, MAX_FILE + 1),
                (None, Some(read)) => read(&path),
                _ => Err("no file reader".to_string()),
            };
            match read {
                Ok(bytes) => (name, bytes),
                Err(e) => return Ok(Err(e)),
            }
        }
    };
    let name = std::path::Path::new(&name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if bytes.len() > MAX_FILE {
        return Ok(Err(tl!("The file is larger than 4 MiB, the most a plug-in panel is given.").to_string()));
    }
    Ok(Ok((name, bytes)))
}

/// The file extensions a file field's `extensions` list: lower-case letters and digits, 1-16 of
/// them each, at most 16 extensions; others are left out.
fn extensions(it: &Value) -> Vec<String> {
    let valid = |e: &&str| (1..=16).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let list = it.get("extensions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    list.iter().filter_map(Value::as_str).filter(valid).take(16).map(str::to_string).collect()
}

/// What drawing a panel's items collects: the values set, the groups folded, and the events to
/// send, in order.
struct Fields<'a> {
    panel: &'a str,
    /// The installation of the plug-in drawn ([`Plugin::serial`]).
    serial: u64,
    /// What an edit held in a slider is for ([`edit_target`]).
    target: (u64, usize),
    values: &'a mut Map<String, Value>,
    groups: &'a mut BTreeMap<String, bool>,
    events: &'a mut Vec<Value>,
    /// The file field clicked: its id and the extensions it takes.
    pick: &'a mut Option<(String, Vec<String>)>,
    /// Whether file fields can show an open dialog here.
    can_pick: bool,
    /// How many more items may be drawn.
    budget: &'a mut usize,
    /// The field that a number typed past its limits was set for in this pass.
    range: &'a mut Option<AtLimit>,
}

/// A number field that was set to a limit of its range.
struct AtLimit {
    field: String,
    value: f64,
    /// The message that names the range.
    message: String,
}

impl Fields<'_> {
    fn items(&mut self, ui: &mut Ui, items: &[Value], depth: usize) {
        for it in items {
            if *self.budget == 0 {
                return;
            }
            *self.budget -= 1;
            self.item(ui, it, depth);
        }
    }

    /// One item: `text`, `heading`, `separator`, `button`, `file` (a button that opens a file
    /// dialog for its `extensions`; off where the app can show none), `string` (a text field,
    /// `multiline` for several lines), `number` and `int` (`min`, `max`, `step`, `unit`), `bool` (a
    /// checkbox), `choice` (a dropdown of `options`), `row` (its `items` side by side) or `group`
    /// (its `items` under a `label` that folds, `open` at first unless it says `false`). A control
    /// is named by its `label`, else by its `id`.
    fn item(&mut self, ui: &mut Ui, it: &Value, depth: usize) {
        let s = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or_default();
        let id = s("id");
        let label = if s("label").is_empty() { id.to_string() } else { s("label").to_string() };
        // The installation is part of a control's identity, so a draft typed for one is never sent
        // to a plug-in installed in its place.
        let key = (self.panel.to_string(), self.serial, id.to_string());
        let enabled = it.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        match s("type") {
            "text" => {
                Text::new(s("text").to_string()).show(ui);
            }
            "heading" => {
                Text::new(s("text").to_string()).role(TypeRole::BodyStrong).show(ui);
            }
            "separator" => {
                Divider::horizontal().show(ui);
            }
            "button" if !id.is_empty() => {
                if Button::new(label).id_salt(key).enabled(enabled).show(ui).clicked() {
                    self.events.push(json!({ "type": "click", "target": id }));
                }
            }
            "file" if !id.is_empty() => {
                if Button::new(label).id_salt(key).enabled(enabled && self.can_pick).show(ui).clicked() {
                    *self.pick = Some((id.to_string(), extensions(it)));
                }
            }
            "string" if !id.is_empty() => {
                let lines = if it.get("multiline").and_then(Value::as_bool).unwrap_or(false) { 4 } else { 1 };
                let now = self.values.get(id).and_then(Value::as_str).unwrap_or_default().to_string();
                let mut typed = None;
                Field::new(label.clone()).id_salt(key.clone()).show(ui, |ui, _| {
                    typed = TextField::new(label.clone(), Bind::given(now.clone()))
                        .lines(lines)
                        .id_salt(key.clone())
                        .show(ui)
                        .events
                        .committed()
                        .cloned();
                });
                if let Some(text) = typed.filter(|t| *t != now) {
                    self.set(id, json!(text));
                }
            }
            kind @ ("number" | "int") if !id.is_empty() => {
                let int = kind == "int";
                let num = |k: &str| it.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
                let NumberBounds { min, max, fits } = number_bounds(it);
                let now = self.values.get(id).and_then(Value::as_f64).unwrap_or(0.0);
                let (step, unit) = (num("step").filter(|s| *s > 0.0), s("unit"));
                // Answers are validated before they are kept. A number-only row keeps its old path.
                let slider = vectorcraft_plugins::panel::numeric_slider(it).ok().flatten();
                let (mut typed, mut message) = (None, None);
                Field::new(label.clone()).id_salt(key.clone()).show(ui, |ui, _| {
                    if let Some(spec) = &slider {
                        let mut field = SliderField::new(label.clone(), Bind::given(now), spec.range.clone())
                            .layout(SliderFieldLayout::Inline)
                            .id_salt(key.clone())
                            .edit_target(self.target)
                            .enabled(enabled)
                            .typed_decimals(if spec.integer { 0 } else { 12 })
                            .commit_typed(true);
                        if let Some(step) = spec.step {
                            field = field.step(step);
                        }
                        if !unit.is_empty() {
                            field = field.unit(unit.to_string());
                        }
                        let out = field.show(ui);
                        note_range(ui, out.out_of_range.as_ref(), &mut message);
                        typed = out.edit.events.committed().copied();
                        return;
                    }
                    let mut field = NumberField::new(label.clone(), Bind::given(Some(now))).range(min..=max).id_salt(key.clone());
                    if let Some(step) = step {
                        field = field.step(step);
                    }
                    if !unit.is_empty() {
                        field = field.unit(unit.to_string());
                    }
                    if int {
                        field = field.commit_decimals(0);
                    }
                    let out = field.show(ui);
                    // A field whose range holds no value keeps its number whatever is typed.
                    note_range(ui, out.out_of_range.as_ref().filter(|_| fits), &mut message);
                    typed = out.edit.events.committed().copied().flatten();
                });
                let typed = typed.filter(|_| fits).map(|v| (if int { v.round() } else { v }).clamp(min, max));
                if let Some(message) = message {
                    *self.range = Some(AtLimit { field: id.to_string(), value: typed.unwrap_or(now), message });
                }
                if let Some(v) = typed.filter(|v| *v != now) {
                    self.set(id, if int { json!(v as i64) } else { json!(v) });
                }
            }
            "bool" if !id.is_empty() => {
                let on = self.values.get(id).and_then(Value::as_bool).unwrap_or(false);
                if let Some(now) = Checkbox::new(Bind::given(on)).label(label).id_salt(key).show(ui).value().copied().filter(|now| *now != on) {
                    self.set(id, json!(now));
                }
            }
            "choice" if !id.is_empty() => {
                let options: Vec<&str> =
                    it.get("options").and_then(Value::as_array).map(|o| o.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                let entries: Vec<Entry<usize>> = options.iter().enumerate().map(|(i, o)| Entry::new(i, o.to_string())).collect();
                let now = self.values.get(id).and_then(Value::as_str).and_then(|v| options.iter().position(|o| *o == v));
                let mut picked = None;
                Field::new(label.clone()).id_salt(key.clone()).show(ui, |ui, _| {
                    let value = now.map_or(Mixed::Mixed, Mixed::Same);
                    picked = Select::new(label.clone(), Bind::given(value), &entries).id_salt(key.clone()).show(ui).events.committed().copied();
                });
                if let Some(o) = picked.filter(|i| Some(*i) != now).and_then(|i| options.get(i)) {
                    self.set(id, json!(o));
                }
            }
            "row" if depth < MAX_DEPTH => {
                let items = it.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                Row::new().wrap(true).show(ui, |ui, _| self.items(ui, &items, depth + 1));
            }
            "group" if depth < MAX_DEPTH => {
                let items = it.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                let group = if id.is_empty() { label.clone() } else { id.to_string() };
                let mut open = self.groups.get(&group).copied().unwrap_or_else(|| it.get("open").and_then(Value::as_bool).unwrap_or(true));
                let mut drawn = false;
                Section::new(label).id_salt((self.panel.to_string(), "group", group.clone())).open(Bind::bound(&mut open)).show(ui, |ui, _| {
                    drawn = true;
                    self.items(ui, &items, depth + 1);
                });
                // Folded, its items still count, so the items after it are the ones the panel
                // takes values from ([`given_values`]).
                if !drawn {
                    skip_items(&items, depth + 1, self.budget);
                }
                self.groups.insert(group, open);
            }
            _ => {}
        }
    }

    /// Field `id` was set to `value`: an event to send.
    fn set(&mut self, id: &str, value: Value) {
        self.values.insert(id.to_string(), value.clone());
        self.events.push(json!({ "type": "change", "target": id, "value": value }));
    }
}
