//! Keyboard Shortcuts' rows for on/off settings. A row of the Preferences tab ([`TOGGLE`]) turns a preference on or off
//! for good. A row of the While Held tab ([`WHILE_HELD`]) gives a view command's or a preference's setting the opposite
//! value from the press of its key to the release. No row has a default shortcut.
//!
//! A held value is never saved: [`own_values`] puts each setting's own value in the settings the app saves. The
//! setting changes without a command, so a held key adds no undo step and records no action step.

use std::collections::HashSet;
use std::sync::OnceLock;

use craft::keymap::CommandRef;
use craft::ui::contract::{Politeness, announce};
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::prefscmds::{PrefKind, spec};
use vectorcraft_ui_dialogs::prefs_dialog::controls::{TITLE_BAR_LABEL, TITLE_BARS, title_bar, title_bar_prefs};

use crate::doc_windows::views::view_by_id_mut;
use crate::state::{UiState, ViewFlags};
use crate::{VectorcraftApp, menus};

/// The command of a row of the Preferences tab, with the preference as `key`.
pub(crate) const TOGGLE: &str = "ui.preferences.toggle";

/// What the key of preference `key`'s row of the Preferences tab runs.
pub(crate) fn toggle_command(key: &str) -> CommandRef {
    CommandRef::with_params(TOGGLE, json!({ "key": key }))
}

/// The command of a row of the While Held tab, with the setting as `command` or `preference`.
pub(crate) const WHILE_HELD: &str = "ui.whileHeld";

/// The While Held tab's name and the first part of its rows' menu path.
pub(crate) const WHILE_HELD_LABEL: &str = tl_later!("While Held");

/// The Preferences tab's name and the first part of its rows' menu path.
pub(crate) const PREFERENCES_LABEL: &str = tl_later!("Preferences");

/// Title Bar choices and their existing shortcut keys. Each shortcut alternates its choice with Automatic.
const TITLE_BAR_SHORTCUTS: [(&str, &str, &str); 2] =
    [("systemTitleBar", "system", tl_later!("Title Bar (System)")), ("appTitleBar", "app", tl_later!("Title Bar (VectorCraft)"))];

/// A view command whose setting a held key can invert.
#[derive(Debug)]
struct ViewSwitch {
    command: &'static str,
    /// The setting's name in English, the same whether it is on or off.
    label: &'static str,
    /// The setting. Outline is stored on each view.
    flag: Option<fn(&mut ViewFlags) -> &mut bool>,
}

const fn view(command: &'static str, label: &'static str, flag: fn(&mut ViewFlags) -> &mut bool) -> ViewSwitch {
    ViewSwitch { command, label, flag: Some(flag) }
}

static VIEW_SWITCHES: [ViewSwitch; 23] = [
    view("view.smartGuides", tl_later!("Smart Guides"), |v| &mut v.smart_guides),
    view("view.snapToGrid", tl_later!("Snap to Grid"), |v| &mut v.snap_to_grid),
    view("view.snapToPoint", tl_later!("Snap to Point"), |v| &mut v.snap_to_point),
    view("view.snapToPixel", tl_later!("Snap to Pixel"), |v| &mut v.snap_to_pixel),
    view("view.snapToGlyph", tl_later!("Snap to Glyph"), |v| &mut v.snap_to_glyph),
    ViewSwitch { command: "view.outline", label: tl_later!("Outline"), flag: None },
    view("view.pixelPreview", tl_later!("Pixel Preview"), |v| &mut v.pixel_preview),
    view("view.trimView", tl_later!("Trim View"), |v| &mut v.trim_view),
    view("view.guides", tl_later!("Guides"), |v| &mut v.guides),
    view("view.grid", tl_later!("Grid"), |v| &mut v.grid),
    view("view.rulers", tl_later!("Rulers"), |v| &mut v.rulers),
    view("view.edges", tl_later!("Edges"), |v| &mut v.edges),
    view("view.artboards", tl_later!("Artboards"), |v| &mut v.artboards),
    view("view.boundingBox", tl_later!("Bounding Box"), |v| &mut v.bounding_box),
    view("view.cornerWidget", tl_later!("Corner Widget"), |v| &mut v.corner_widgets),
    view("view.shapeWidgets", tl_later!("Shape Widgets"), |v| &mut v.shape_widgets),
    view("view.textThreads", tl_later!("Text Threads"), |v| &mut v.text_threads),
    view("view.gradientAnnotator", tl_later!("Gradient Annotator"), |v| &mut v.gradient_annotator),
    view("view.livePaintGaps", tl_later!("Live Paint Gaps"), |v| &mut v.live_paint_gaps),
    view("view.curvatureComb", tl_later!("Curvature Comb"), |v| &mut v.curvature_comb),
    view("view.objectCenters", tl_later!("Object Centers"), |v| &mut v.object_centers),
    view("view.template", tl_later!("Template"), |v| &mut v.templates),
    view("type.hiddenCharacters", tl_later!("Hidden Characters"), |v| &mut v.hidden_chars),
];

/// The categories of the preferences that a held key can invert. The preferences of the other categories choose how the
/// app starts, saves, exports or lays out its window.
const HELD_CATEGORIES: [&str; 8] =
    ["General", "Selection & Anchor Display", "Type", "Units", "Guides & Grid", "Smart Guides", "Slices", "Clipboard Handling"];

/// The preferences of [`HELD_CATEGORIES`] that a held key does not invert: those read when the app starts, a document is
/// made or a script opens, those about held keys, and those whose change does something that turning them back does not
/// undo (Lock Guides by Default locks the guides).
const NOT_HELD: [&str; 12] = [
    "showExternalScriptWarning",
    "runStartupScripts",
    "showHomeScreen",
    "actionStudioAutoRecord",
    "newDocumentClipboardPreset",
    "altSelectsMenuBar",
    "holdToolKeys",
    "holdShortcuts",
    "trimInnerStrokeLobes",
    "lockGuidesByDefault",
    "dimensionOptionsPerDocument",
    "loadDocumentFonts",
];

// ---------- the rows ----------

/// A row of Keyboard Shortcuts: what its key runs, its label and its menu path, in English.
pub(crate) struct Row {
    pub(crate) command: CommandRef,
    pub(crate) label: &'static str,
    pub(crate) group: String,
}

/// The rows of the Preferences tab, then those of the While Held tab.
pub(crate) fn rows() -> &'static [Row] {
    static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let path = |parts: [&str; 3]| parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" › ");
        let toggles = crate::prefs_dialog::switches().map(|(spec, page, section)| Row {
            command: toggle_command(spec.key),
            label: spec.label,
            group: path([PREFERENCES_LABEL, page, section]),
        });
        let title_bars = TITLE_BAR_SHORTCUTS.iter().filter(|_| crate::prefs_dialog::TITLE_BAR_CHOICE).map(|&(key, _, label)| Row {
            command: toggle_command(key),
            label,
            group: path([PREFERENCES_LABEL, "User Interface", "Window"]),
        });
        let views = VIEW_SWITCHES.iter().map(|switch| Row {
            command: CommandRef::with_params(WHILE_HELD, json!({ "command": switch.command })),
            label: switch.label,
            group: path([WHILE_HELD_LABEL, if switch.command.starts_with("type.") { "Type" } else { "View" }, ""]),
        });
        let held = crate::prefs_dialog::switches().filter(|(spec, ..)| can_hold(spec.key)).map(|(spec, page, section)| Row {
            command: CommandRef::with_params(WHILE_HELD, json!({ "preference": spec.key })),
            label: spec.label,
            group: path([WHILE_HELD_LABEL, page, section]),
        });
        toggles.chain(title_bars).chain(views).chain(held).collect()
    })
}

/// Whether `command` is what one of [`rows`] runs.
pub(crate) fn has_row(command: &CommandRef) -> bool {
    static KEYS: OnceLock<HashSet<String>> = OnceLock::new();
    matches!(command.id.as_str(), TOGGLE | WHILE_HELD)
        && KEYS.get_or_init(|| rows().iter().map(|row| row.command.key()).collect()).contains(&command.key())
}

/// Whether a held key can invert the on/off preference `key`.
fn can_hold(key: &str) -> bool {
    spec(key).is_some_and(|spec| matches!(spec.kind, PrefKind::Bool) && HELD_CATEGORIES.contains(&spec.category)) && !NOT_HELD.contains(&key)
}

// ---------- the commands ----------

/// Runs command `id` when it is [`TOGGLE`] or [`WHILE_HELD`].
pub(crate) fn run_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        TOGGLE => Some(toggle(app, params)),
        WHILE_HELD => Some(Err(format!("{WHILE_HELD} acts only while its key is held; run the view command or {TOGGLE} instead"))),
        _ => None,
    }
}

/// Turns the preference `key` on or off, saves it and returns whether it is on now.
fn toggle(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    menus::run::only_params(params, &["key"])?;
    let key = params.get("key").and_then(Value::as_str).ok_or("`key` must be the key of an on/off preference")?;
    if crate::prefs_dialog::TITLE_BAR_CHOICE
        && let Some(&(_, choice, _)) = TITLE_BAR_SHORTCUTS.iter().find(|&&(stored, ..)| stored == key)
    {
        let prefs = &app.session.prefs;
        let on = title_bar(prefs.system_title_bar, prefs.app_title_bar) != choice;
        let next = if on { choice } else { "automatic" };
        let (system, integrated) = title_bar_prefs(next).ok_or("unknown Title Bar choice")?;
        crate::prefs_dialog::save(app, Map::from_iter([("systemTitleBar".into(), json!(system)), ("appTitleBar".into(), json!(integrated))]))?;
        if let Some(ctx) = &app.ui_ctx
            && let Some(&(_, label)) = TITLE_BARS.iter().find(|&&(id, _)| id == next)
        {
            let text = tl!("{setting} is set to {value}");
            announce(ctx, crate::i18n::fmt(text, &[("setting", tl!(TITLE_BAR_LABEL)), ("value", tl!(label))]), Politeness::Polite);
        }
        return Ok(json!(on));
    }
    let spec = spec(key).ok_or_else(|| format!("unknown preference `{key}`"))?;
    if !matches!(spec.kind, PrefKind::Bool) {
        return Err(format!("`{key}` is not an on/off preference"));
    }
    if !crate::prefs_dialog::switches().any(|(spec, ..)| spec.key == key) {
        return Err(format!("`{key}` has no row in Keyboard Shortcuts › Preferences on this platform; set it with prefs.set"));
    }
    let on = !preference(app, key).ok_or_else(|| format!("`{key}` has no value"))?;
    check_preference(app, key, on)?;
    crate::prefs_dialog::save_switch(app, key, on)?;
    if key == "touchWorkspace" {
        crate::workspaces::sync_touch_workspace(app, app.touch_screen);
    }
    say_state(app, spec.label, on);
    Ok(json!(on))
}

/// Checks whether the window can apply the new preference value.
fn check_preference(app: &VectorcraftApp, key: &str, on: bool) -> Result<(), String> {
    if on && key == "invertTextSelection" && app.services.invert_triangles.is_none() {
        return Err(tl!("This window cannot invert the colors under selected text.").to_string());
    }
    Ok(())
}

/// Says that the setting `label` is `on` or off to a screen reader.
fn say_state(app: &VectorcraftApp, label: &str, on: bool) {
    if let Some(ctx) = &app.ui_ctx {
        let text = if on { tl!("{setting} is on") } else { tl!("{setting} is off") };
        announce(ctx, crate::i18n::fmt(text, &[("setting", crate::i18n::t(label))]), Politeness::Polite);
    }
}

/// The preference that `command` turns on or off ([`TOGGLE`]).
pub(crate) fn toggled(command: &CommandRef) -> Option<&str> {
    (command.id == TOGGLE).then(|| command.params.get("key")?.as_str()).flatten()
}

/// Whether the on/off preference `key` is on.
fn preference(app: &VectorcraftApp, key: &str) -> Option<bool> {
    preferences(app)(key)
}

/// Whether each on/off preference is on now, by its key. The preferences are read once.
pub(crate) fn preferences(app: &VectorcraftApp) -> impl Fn(&str) -> Option<bool> + use<> {
    let values = app.session.prefs.to_json();
    move |key| match key {
        // Every session of the process draws with one value of this setting.
        "trimInnerStrokeLobes" => Some(vectorcraft_render::effects::stroke::trims_inner_lobes_globally()),
        _ => values.get(key).and_then(Value::as_bool),
    }
}

// ---------- held keys ----------

/// What a held key inverts.
#[derive(Clone, Copy, Debug)]
enum Setting {
    View(fn(&mut ViewFlags) -> &mut bool),
    /// Outline of a view, identified by document uid and view runtime id.
    Outline((u64, u64)),
    Preference(&'static str),
}

/// A setting whose key is down.
#[derive(Debug)]
struct HeldSwitch {
    /// The key of the command the held key fired, which its release names.
    command: String,
    setting: Setting,
    /// The setting's English name.
    label: &'static str,
    /// The setting's own value, which comes back.
    own: bool,
    /// How many keys hold it.
    keys: usize,
    /// The setting went back or was changed another way before the release. Its keys do nothing until all are let go.
    over: bool,
}

/// The settings whose keys are down.
#[derive(Debug, Default)]
pub(crate) struct HeldSwitches {
    list: Vec<HeldSwitch>,
    /// A key's press or release hid the guides, which leave the selection once no gesture runs.
    guides_hidden: bool,
    /// A command ends holds: [`after_command`] says the state it leaves them in.
    quiet: bool,
}

/// Runs the press, repeat or release of a key with a While Held shortcut, and says whether `fired` was one.
pub(super) fn run_held(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> bool {
    if fired.command.id != WHILE_HELD || fired.source != FireSource::Key {
        return false;
    }
    match fired.phase {
        FirePhase::Press => {
            if let Err(e) = press(app, ctx, fired) {
                app.status(e);
            }
        }
        FirePhase::Repeat => {}
        FirePhase::Release => release(app, &fired.command.key()),
    }
    ctx.request_repaint();
    true
}

/// Inverts the setting of `fired`'s command. A second key for a setting already inverted keeps it so.
fn press(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> Result<(), String> {
    let command = fired.command.key();
    settle(app);
    if let Some(held) = app.held_switches.list.iter_mut().find(|held| held.command == command) {
        held.keys += 1;
        return Ok(());
    }
    let (setting, label) = setting_of(app, &fired.command.params)?;
    let own = read(app, setting).ok_or("no document")?;
    if let Setting::Preference(key) = setting {
        check_preference(app, key, !own)?;
    }
    write(app, setting, !own)?;
    app.held_switches.list.push(HeldSwitch { command, setting, label, own, keys: 1, over: false });
    let text = if own { tl!("{setting} is off while the key is held") } else { tl!("{setting} is on while the key is held") };
    announce(ctx, crate::i18n::fmt(text, &[("setting", crate::i18n::t(label))]), Politeness::Polite);
    Ok(())
}

/// The setting that the params of [`WHILE_HELD`] name, with its English label.
fn setting_of(app: &VectorcraftApp, params: &Value) -> Result<(Setting, &'static str), String> {
    if let Some(id) = params.get("command").and_then(Value::as_str) {
        let switch = VIEW_SWITCHES.iter().find(|switch| switch.command == id).ok_or_else(|| format!("a held key can't invert `{id}`"))?;
        if app.ui.view.trim_view && matches!(id, "view.guides" | "view.grid") {
            return Err(menus::TRIM_VIEW_HIDES.into());
        }
        let setting = match switch.flag {
            Some(flag) => Setting::View(flag),
            None => Setting::Outline(active_view_id(app).ok_or("no active view")?),
        };
        return Ok((setting, switch.label));
    }
    let key = params.get("preference").and_then(Value::as_str).ok_or("give `command` or `preference`")?;
    let spec = spec(key).filter(|spec| can_hold(spec.key)).ok_or_else(|| format!("a held key can't invert `{key}`"))?;
    Ok((Setting::Preference(spec.key), spec.label))
}

/// One key of `command` was let go: the last one puts the setting back, also during a drag.
fn release(app: &mut VectorcraftApp, command: &str) {
    settle(app);
    let Some(i) = app.held_switches.list.iter().position(|held| held.command == command) else { return };
    let Some(held) = app.held_switches.list.get_mut(i) else { return };
    held.keys = held.keys.saturating_sub(1);
    if held.keys == 0 {
        let held = app.held_switches.list.remove(i);
        if !held.over {
            put_back(app, &held);
        }
    }
}

/// Once per pass: every setting goes back when a dialog or a menu takes the keys, and Outline goes back when another
/// view becomes active. A setting changed another way while its key is down keeps that change.
pub(super) fn follow(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.held_switches.guides_hidden && !app.session.tool_busy() && !app.session.pointer_held() {
        app.held_switches.guides_hidden = false;
        if menus::run::hidden_guides_selected(app) {
            // Deselecting a document that is open cannot fail. The release of a key records no action step.
            let _ = app.run_for_download("select.none", json!({}));
        }
    }
    if app.held_switches.list.is_empty() {
        return;
    }
    if ctx.input(|i| i.keys_down.is_empty()) {
        app.held_switches.list.retain(|held| !held.over);
    }
    if app.dialog_has_keys() {
        end(app);
        return;
    }
    let active = active_view_id(app);
    end_where(app, |held| matches!(held.setting, Setting::Outline(id) if Some(id) != active));
}

fn active_view_id(app: &VectorcraftApp) -> Option<(u64, u64)> {
    Some((app.session.active()?.uid, app.view()?.runtime_id))
}

/// Puts every inverted setting back now.
pub(crate) fn end(app: &mut VectorcraftApp) {
    end_where(app, |_| true);
}

/// Before command `id` runs with `params`: a command that writes or replaces settings, or saves them somewhere, finds
/// their own values, and one that sets an inverted setting sets it for good. Returns the holds this ended, for
/// [`after_command`].
pub(crate) fn before_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Vec<String> {
    if app.held_switches.list.is_empty() {
        return Vec::new();
    }
    settle(app);
    let mut ended: Vec<String> = app.held_switches.list.iter().filter(|held| !held.over).map(|held| held.command.clone()).collect();
    app.held_switches.quiet = true;
    end_for(app, id, params);
    app.held_switches.quiet = false;
    ended.retain(|command| app.held_switches.list.iter().any(|held| held.over && held.command == *command));
    ended
}

/// After a command for which [`before_command`] ended the holds `ended`. When it was `refused`, each of their settings
/// that still has its own value is inverted again while its key is down, as if nothing had happened. The state of every
/// other one is announced.
pub(crate) fn after_command(app: &mut VectorcraftApp, ended: &[String], refused: bool) {
    if ended.is_empty() {
        return;
    }
    let mut list = std::mem::take(&mut app.held_switches.list);
    for held in list.iter_mut().filter(|held| held.over && ended.contains(&held.command)) {
        let now = read(app, held.setting);
        if refused && now == Some(held.own) && write(app, held.setting, !held.own).is_ok() {
            held.over = false;
        } else if let Some(on) = now {
            say_state(app, held.label, on);
        }
    }
    app.held_switches.list = list;
}

/// Ends the holds of the settings that command `id` with `params` reads or writes.
fn end_for(app: &mut VectorcraftApp, id: &str, params: &Value) {
    match id {
        "prefs.set" => {
            let given = |key: &str| {
                params.get("key").and_then(Value::as_str) == Some(key) || params.get("values").is_some_and(|values| values.get(key).is_some())
            };
            end_where(app, |held| matches!(held.setting, Setting::Preference(key) if given(key)));
        }
        "prefs.export" => end_where(app, |held| matches!(held.setting, Setting::Preference(_))),
        "prefs.import" | "prefs.reset" => end(app),
        "file.new" if params.get("previewMode").and_then(Value::as_str).is_some_and(|mode| mode.eq_ignore_ascii_case("pixel")) => {
            end_views(app, &["view.pixelPreview"]);
        }
        // New Window copies the current view's Outline state.
        "window.newWindow" => end_views(app, &["view.outline"]),
        "view.shapeWidgets" if params.get("on").and_then(Value::as_bool).is_some() => end_views(app, &[id]),
        "view.videoRulers" => end_views(app, &["view.rulers"]),
        menus::snapping_presets::COMMAND if params.get("preset").and_then(Value::as_str).is_some() => {
            end_views(app, &["view.smartGuides", "view.snapToPoint", "view.snapToGrid", "view.snapToPixel", "view.snapToGlyph"]);
        }
        // A workspace keeps whether the rulers show, and can set the other settings.
        "window.workspace" | "window.workspace.reset" | "window.workspace.new" | "window.workspace.options" => {
            end_views(app, &crate::workspaces::options::KEPT_VIEWS);
        }
        "window.workspace.setOptions" => {
            let given = |id: &str| id.strip_prefix("view.").is_some_and(|key| params.get(key).is_some());
            let views: Vec<_> = crate::workspaces::options::KEPT_VIEWS.into_iter().filter(|id| given(id)).collect();
            end_views(app, &views);
        }
        "command.batch" | "action.batch" => {
            for step in params.get("commands").and_then(Value::as_array).into_iter().flatten() {
                if let Some(id) = step.get("command").and_then(Value::as_str) {
                    end_for(app, id, step.get("params").unwrap_or(&Value::Null));
                }
            }
        }
        _ => {}
    }
}

/// Puts back the inverted settings of these view commands.
pub(crate) fn end_views(app: &mut VectorcraftApp, commands: &[&str]) {
    if app.held_switches.list.is_empty() {
        return;
    }
    let keys: Vec<_> = commands.iter().map(|id| CommandRef::with_params(WHILE_HELD, json!({"command": id})).key()).collect();
    end_where(app, |held| keys.contains(&held.command));
}

/// Puts the own value of each inverted setting in `ui`, the settings to save.
pub(crate) fn own_values(app: &VectorcraftApp, ui: &mut UiState) {
    for held in app.held_switches.list.iter().filter(|held| !held.over) {
        match held.setting {
            Setting::View(flag) => *flag(&mut ui.view) = held.own,
            Setting::Preference(key) => {
                if let Some(value) = ui.engine_prefs.get_mut(key) {
                    *value = json!(held.own);
                }
            }
            // The settings hold no document's view.
            Setting::Outline(_) => {}
        }
    }
}

/// Ends the holds that `ends` picks.
fn end_where(app: &mut VectorcraftApp, ends: impl Fn(&HeldSwitch) -> bool) {
    settle(app);
    let mut list = std::mem::take(&mut app.held_switches.list);
    for held in list.iter_mut().filter(|held| !held.over && ends(held)) {
        held.over = true;
        put_back(app, held);
    }
    app.held_switches.list = list;
}

/// Marks each hold over whose setting no longer has the inverted value: it was changed another way, or its document
/// closed.
fn settle(app: &mut VectorcraftApp) {
    let mut list = std::mem::take(&mut app.held_switches.list);
    for held in list.iter_mut().filter(|held| !held.over) {
        held.over = read(app, held.setting) != Some(!held.own);
    }
    app.held_switches.list = list;
}

/// Restores the setting and announces its state.
fn put_back(app: &mut VectorcraftApp, held: &HeldSwitch) {
    if let Err(e) = write(app, held.setting, held.own) {
        app.status(e);
    } else if !app.held_switches.quiet {
        say_state(app, held.label, held.own);
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// The value of `setting` now, if it still exists.
fn read(app: &mut VectorcraftApp, setting: Setting) -> Option<bool> {
    match setting {
        Setting::View(flag) => Some(*flag(&mut app.ui.view)),
        Setting::Outline(id) => view_by_id_mut(app, id).map(|view| view.outline),
        Setting::Preference(key) => preference(app, key),
    }
}

/// Gives `setting` the value `on`, for this run of the app only.
fn write(app: &mut VectorcraftApp, setting: Setting, on: bool) -> Result<(), String> {
    match setting {
        Setting::View(flag) => {
            let shown = app.ui.view.guides_shown();
            *flag(&mut app.ui.view) = on;
            app.held_switches.guides_hidden |= shown && !app.ui.view.guides_shown();
        }
        Setting::Outline(id) => view_by_id_mut(app, id).ok_or("no such view")?.outline = on,
        Setting::Preference(key) => {
            let mut prefs = app.session.prefs.clone();
            // Applying preferences publishes this one for the whole process, so it is given the value in use.
            let lobes = vectorcraft_render::effects::stroke::trims_inner_lobes_globally();
            let values: Map<String, Value> =
                [("trimInnerStrokeLobes", lobes), (key, on)].into_iter().map(|(key, on)| (key.to_string(), json!(on))).collect();
            prefs.set_values(&values)?;
            app.session.apply_prefs(prefs);
        }
    }
    app.run_count = app.run_count.wrapping_add(1);
    Ok(())
}

#[cfg(test)]
mod tests;
