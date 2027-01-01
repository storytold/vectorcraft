//! Edit → Preferences (⌘K): the framework's Preferences window over the engine's preference table
//! ([`PREF_SPECS`]). The window edits a draft ([`PrefsWindow::draft`]; one key per preference, so agents can
//! `ui.dialog.set` any of them) and OK applies the rows changed in it through `prefs.set`. Also: persistence of engine prefs inside
//! `UiState` and the per-frame application of the UI-side preferences ([`runtime`]).

use std::collections::HashSet;
use std::sync::OnceLock;

// PLAN: assumed import paths of the framework items below through the `craft_ui` facade (it re-exports the dialog
// host, the standard prompt, the colour picker dialog, `Bind`, `SaveKey` and the preferences pattern).
use craft::automation::{dialogs, protocol::Params};
use craft::color_ui::ui::ColorPickerDialog;
use craft::host::{PickRequest, Picked};
use craft::keymap::CommandRef;
use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogHost, DialogId, PromptChoice, StandardPrompt};
use craft::ui::patterns::preferences::{PreferencesDraft as _, PreferencesState, PreferencesWindow, SettingsDraft};
use craft::ui::runtime::memory::SaveKey;
use serde_json::{Map, Value, json};
use vectorcraft_engine::Prefs;
use vectorcraft_engine::cmd::prefscmds::{PREF_CATEGORIES, PREF_GROUPS, PREF_SPECS, PrefControl, PrefKind, PrefSpec, spec, validate};

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};
use crate::i18n::LangExt as _;
use crate::workspaces::options;

#[cfg(not(target_arch = "wasm32"))]
mod agent_setup;
use vectorcraft_ui_dialogs::prefs_dialog::controls;
use vectorcraft_ui_dialogs::prefs_dialog::descriptions;
mod model;
pub(crate) mod moved;
#[cfg(not(target_arch = "wasm32"))]
mod outside_folders;
use vectorcraft_ui_dialogs::prefs_dialog::placement;
mod runtime;
use vectorcraft_ui_dialogs::prefs_dialog::script_access;

pub(crate) use descriptions::description;
pub(crate) use placement::section_titles;
pub use runtime::*;

use model::Live;

/// The folder preferences, each shown as a path with Browse… where the host can pick a folder.
const FOLDER_ROWS: [&str; 4] = ["fontsFolder", "pluginsFolder", "recoveryFolder", "templatesFolder"];

/// The values of [`FOLDER_ROWS`], in its order.
type FolderValues = [Option<String>; FOLDER_ROWS.len()];

/// UI-only fields shown in the dialog (backed by `UiState`, not engine prefs).
pub const UI_FIELDS: &[(&str, &str, &str)] = &[
    ("__smartGuides", "Smart Guides", "Smart Guides (View → Smart Guides)"),
    ("__snapToGrid", "Guides & Grid", "Snap to Grid"),
    ("__taskBar", "General", "Enable Contextual Task Bar"),
];

/// The pages a search finds by the names on them, each with those names in English and in `lang`: the drawing-related
/// pages, or with `every` each page the window of `app` has. The names follow the actual row placement rather than the
/// engine's preference categories (which can differ from the window). A page with no placed rows has no names. The pages
/// `every` adds leave out the rows the window hides here.
pub(crate) fn page_search_words(app: &VectorcraftApp, lang: crate::i18n::Lang, every: bool) -> impl Iterator<Item = (&'static str, String)> {
    let drawing = |id: &str| matches!(id, "Selection & Anchor Display" | "Type" | "Units" | "Guides & Grid" | "Smart Guides" | "Slices");
    categories(app).filter(move |id| every || drawing(id)).map(move |id| {
        let mut words = Vec::new();
        for section in placement::page(id).into_iter().flat_map(|page| page.sections) {
            if !section.title.is_empty() {
                words.push(section.title);
                words.push(crate::i18n::tr(lang, section.title));
            }
            let listed = section.keys.iter().filter(|key| drawing(id) || model::shown_here(app, key));
            for label in listed.flat_map(|key| model::labels_of(key)) {
                words.push(label);
                words.push(crate::i18n::tr(lang, label));
            }
        }
        (id, words.join("\n"))
    })
}

/// A setting on a page of the window.
pub(crate) struct SettingName {
    /// The page's English name.
    pub(crate) page: &'static str,
    /// The key of its row; `None` for one of the buttons that share a row, and for a setting that a page of the
    /// framework or of the language packs draws.
    pub(crate) key: Option<&'static str>,
    /// Its name in English, as its row or button shows it.
    pub(crate) english: String,
    /// Its name in the language asked for.
    pub(crate) shown: String,
}

/// Every setting the pages show in `app`, page by page, with its name in English and in `lang`.
pub(crate) fn setting_names(app: &VectorcraftApp, lang: crate::i18n::Lang) -> impl Iterator<Item = SettingName> {
    let placed = placement::PREF_PLACEMENT.iter().flat_map(move |page| {
        page.keys().flat_map(move |key| {
            let names = model::row_names(app, lang, key);
            let key = (names.len() == 1).then_some(key);
            names.into_iter().map(move |(english, shown)| SettingName { page: page.id, key, english: english.to_string(), shown: shown.to_string() })
        })
    });
    let packs = crate::language_packs::setting_names().iter().map(move |english| {
        let shown = crate::i18n::tr(lang, english);
        SettingName { page: crate::language_packs::PAGE, key: None, english: english.to_string(), shown: shown.to_string() }
    });
    let agents = agent_names(app, lang).into_iter().map(|(page, english, shown)| SettingName { page, key: None, english, shown });
    placed.chain(packs).chain(agents)
}

/// The command of the command search result for the row `key` of the window: a check box that [`flips`] is turned on or
/// off, and any other row opens the window at it.
pub(crate) fn setting_command(key: &str) -> CommandRef {
    if flips(key) {
        return CommandRef::with_params(crate::shortcuts::switches::TOGGLE, json!({ "key": key }));
    }
    CommandRef::with_params("edit.preferences", json!({ moved::SETTING: key }))
}

/// Whether a pick of the setting `key` in the command search turns it on or off: an on/off preference that has an
/// effect in the app on this platform and is not one of [`model::OPENS_AT_ROW`].
fn flips(key: &str) -> bool {
    static KEYS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    KEYS.get_or_init(|| switches().map(|(spec, ..)| spec.key).filter(|key| !model::OPENS_AT_ROW.contains(key)).collect()).contains(key)
}

/// The name of the row of the on/off preference `key` in English and in `lang`; `None` where the window hides the row.
pub(crate) fn switch_name(app: &VectorcraftApp, lang: crate::i18n::Lang, key: &str) -> Option<(&'static str, &'static str)> {
    model::row_names(app, lang, spec(key)?.key).into_iter().next()
}

/// The settings of the AI Integrations page as it shows them now ([`launcher_decides`]), for [`setting_names`]: the
/// framework's Agents page draws all but Let AI agents use this window and [`outside_folders`].
#[cfg(not(target_arch = "wasm32"))]
fn agent_names(app: &VectorcraftApp, lang: crate::i18n::Lang) -> Vec<(&'static str, String, String)> {
    let Some(launcher) = launcher_decides(app) else { return Vec::new() };
    let words: &[(&str, &str)] = if launcher {
        &[
            ("agents.controlPort", "Control Port"),
            ("agents.readRoot", "Folder agents can open from"),
            ("agents.writeRoot", "Folder agents can save to"),
            ("agents.whenClosed", "When {app} is closed"),
        ]
    } else {
        &[
            ("", tl_later!("Let AI agents use this window")),
            ("agents.allowAgentControl", "Allow Agent Control"),
            ("agents.controlPort", "Control Port"),
        ]
    };
    let named = |template: &str| crate::i18n::fmt(template, &[("app", crate::os_window::name())]);
    let names = |&(id, english): &(&str, &str)| (crate::agents::PAGE_TITLE, named(english), named(crate::i18n::tr_id(lang, id, english)));
    let outside = ("", tl_later!("Let agents use files outside their folders"));
    words.iter().chain([&outside]).map(names).collect()
}

#[cfg(target_arch = "wasm32")]
fn agent_names(_app: &VectorcraftApp, _lang: crate::i18n::Lang) -> Vec<(&'static str, String, String)> {
    Vec::new()
}

/// Whether the AI Integrations page shows the settings that go with the launcher's switch (the suite's `AI-MCP` flag)
/// in place of the window's own. None when the page is absent.
#[cfg(not(target_arch = "wasm32"))]
fn launcher_decides(app: &VectorcraftApp) -> Option<bool> {
    app.agents.as_ref().map(|agents| agents.mcp_flag())
}

/// Host and preference state that can change the settings and pages listed in command search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SettingsHost {
    #[cfg(not(target_arch = "wasm32"))]
    agents: Option<bool>,
    script_access: bool,
    edit_original: bool,
    host_save_in_place: bool,
    web: bool,
    /// Whether the host prints.
    prints: bool,
    mac_modifiers: bool,
    language_packs: bool,
    export_for_screens_extended: bool,
    /// Whether text panels offer East Asian settings.
    show_east_asian_options: bool,
    /// Whether text panels offer Middle Eastern and Indic settings.
    show_indic_options: bool,
}

/// The current host and preference state of `app` that affects settings results.
pub(crate) fn settings_host(app: &VectorcraftApp) -> SettingsHost {
    SettingsHost {
        #[cfg(not(target_arch = "wasm32"))]
        agents: launcher_decides(app),
        script_access: model::shown_here(app, script_access::KEY),
        edit_original: model::shown_here(app, "editOriginal"),
        host_save_in_place: model::shown_here(app, "hostSaveInPlace"),
        web: crate::io::is_web(app),
        prints: app.services.print.is_some(),
        mac_modifiers: crate::keymap::platform().is_mac(),
        language_packs: !crate::language_packs::setting_names().is_empty(),
        export_for_screens_extended: app.session.prefs.export_for_screens_extended,
        show_east_asian_options: app.session.prefs.show_east_asian_options,
        show_indic_options: app.session.prefs.show_indic_options,
    }
}

/// Whether User Interface shows Title Bar, the one choice over `systemTitleBar` and `appTitleBar`: Linux and the BSDs,
/// where the desktop may draw the window's frame. Windows shows the System Title Bar box; it and macOS never read
/// `appTitleBar`.
pub(crate) const TITLE_BAR_CHOICE: bool = cfg!(not(any(target_arch = "wasm32", target_os = "macos", target_os = "windows")));

/// The values an open window last read from the app.
struct Seen {
    prefs: Prefs,
    /// Units ▸ General and the UI-only rows, as [`other_rows`] gives them.
    others: [(&'static str, Value); 4],
}

impl Seen {
    /// What a window without a pending units reset shows of `app`.
    fn now(app: &VectorcraftApp) -> Self {
        Self { prefs: app.session.prefs.clone(), others: other_rows(app, false) }
    }
}

/// The rows that don't show their preference, or have none: Units ▸ General as the units of the open document (as the
/// preference where none is open, or with `units_preference`), and the UI-only rows ([`UI_FIELDS`]).
fn other_rows(app: &VectorcraftApp, units_preference: bool) -> [(&'static str, Value); 4] {
    let document = app.session.active().filter(|_| !units_preference);
    let units = document.map_or_else(|| json!(app.session.prefs.units_general), |st| json!(st.doc.units.key()));
    [
        ("unitsGeneral", units),
        ("__smartGuides", json!(options::shared_switch(&app.ui, "smartGuides"))),
        ("__snapToGrid", json!(options::shared_switch(&app.ui, "snapToGrid"))),
        ("__taskBar", json!(app.ui.task_bar)),
    ]
}

/// The open Preferences window: the framework's page state, the draft being edited and the dialogs it opened.
pub struct PrefsWindow {
    state: PreferencesState,
    draft: SettingsDraft,
    /// The automatic thread count read on open and when Automatic Render Threads is turned off.
    automatic_threads: i64,
    /// The Render Threads value before Automatic Render Threads was turned off, when the row was unedited; `None` once
    /// the row is set or read again.
    render_threads_before_toggle: Option<i64>,
    /// The draft as it was when the window opened or last applied: Apply is enabled while the draft differs.
    opened: SettingsDraft,
    /// Each row's value as the window last read it from the preferences, the document or the UI state. For a group
    /// with staged edits after an options dialog applies, this can hold just the group's applied fields.
    source: SettingsDraft,
    /// What [`PrefsWindow::follow`] compares the app with.
    seen: Seen,
    /// The Units ▸ General value Reset Preferences put in the draft, while it is still the row's value: OK then
    /// leaves the open document's units alone.
    reset_units: Option<String>,
    /// The rows set in the window (by the user, `ui.dialog.set` or a reset) since it last read them. OK writes them
    /// even when they hold the value they were read with: a reset of a row a command changed while the window is
    /// open, or of Units ▸ General, which shows the document's units, is still written.
    touched: std::collections::BTreeSet<String>,
    /// The dialogs drawn in the window's viewport.
    nested: DialogHost,
    /// The viewport the window drew in last pass: its own OS window, or the main window where it shows as a layer.
    viewport: Option<egui::ViewportId>,
    reset_asked: Option<DialogId>,
    /// The options dialog a row's button opened over the window.
    options_asked: Option<model::OptionsAsked>,
    /// The draft's text and choice values, which the model's rows borrow (the draft hands out owned values only).
    strings: std::collections::BTreeMap<String, String>,
    /// General › Script File Access: the file access kept with Always, read when the window opens; `None` where the
    /// session keeps none (no settings folder, and the web).
    script_access: Option<script_access::Access>,
    /// What the last press of a copy button on AI Integrations did, shown under the buttons.
    #[cfg(not(target_arch = "wasm32"))]
    agent_setup_copied: Option<agent_setup::Copied>,
    /// AI Integrations › Let agents use files outside their folders: its question, and why the last press did nothing.
    #[cfg(not(target_arch = "wasm32"))]
    outside_folders: outside_folders::Asked,
    /// Automation drove the window: a pass that carried injected input showed it. OK then saves no agent setting
    /// changed in it until the window closes ([`model::Live`]'s `apply`).
    automated: bool,
    /// Folder values supplied by automation while this window is open. A folder row the person sets loses its own.
    given_folders: std::collections::BTreeMap<&'static str, std::collections::BTreeSet<String>>,
    /// The folder values before an automated pass, also used when that pass applies the draft.
    folders_before_pass: Option<FolderValues>,
    /// Text that injected input typed and a folder row may still commit.
    typed: crate::app::TypedText,
    /// The folder New from Template… and Save as Template… use while `templatesFolder` is empty, read when the window
    /// opens; `None` where there is no home folder (the web).
    templates_default: Option<String>,
    /// Whether the search field held text when the running pass began: the pages then list the preferences whose control
    /// is elsewhere ([`moved`]) and those kept in the tools' own options ([`model::MOVED`]).
    searching: bool,
    /// The preference whose panel or dialog a search result opens, once the running pass has given the page state back.
    leave_for: Option<&'static moved::Moved>,
    /// The search field has held text: from then on the pages also list the settings that are elsewhere
    /// ([`model::ELSEWHERE`]). They stay when the search clears, as picking one of its results does.
    searched: bool,
    /// A row showed a setting that is elsewhere: the window closes as Cancel does once the running pass ends.
    leave: bool,
}

impl PrefsWindow {
    /// The folder rows as the draft holds them.
    fn folder_values(&self) -> FolderValues {
        FOLDER_ROWS.map(|key| self.draft.get(key))
    }

    /// Notes that automation gave the folder row `key` the folder `value`.
    fn remember_folder(&mut self, key: &'static str, value: &str) {
        if !value.is_empty() {
            self.given_folders.entry(key).or_default().insert(value.to_owned());
        }
    }

    /// [`PrefsWindow::remember_folder`] for any field `key`; one that is no folder row is left out.
    fn remember_folder_field(&mut self, key: &str, value: &Value) {
        if let Some(folder) = FOLDER_ROWS.into_iter().find(|&row| row == key)
            && let Some(path) = value.as_str()
        {
            self.remember_folder(folder, path);
        }
    }

    /// Notes who set the folder row `key` in the running pass, in its field or with Browse… (`picked`). What injected
    /// input typed is automation's also when the field commits it in the person's pass. A folder the person sets is
    /// theirs, and so is each one they set in the row after it, also one that automation gave before.
    fn note_folder_edit(&mut self, key: &str, picked: bool) {
        if self.typed.pending() && !picked {
            let folder = self.draft.get::<Value>(key).unwrap_or_default();
            self.remember_folder_field(key, &folder);
        } else if self.folders_before_pass.is_none() {
            self.given_folders.remove(key);
        }
    }

    /// Notes the folder rows that changed since the pass that automation drives began.
    fn remember_folder_edits(&mut self) {
        let Some(before) = self.folders_before_pass.take() else { return };
        for ((key, old), new) in FOLDER_ROWS.into_iter().zip(before).zip(self.folder_values()) {
            if new != old
                && let Some(value) = new
            {
                self.remember_folder(key, &value);
            }
        }
    }

    /// The id of the options dialog a row opened, while it is open over the window.
    fn options_id(&self) -> Option<DialogId> {
        let id = self.options_asked.as_ref()?.id;
        dialogs::open_ids(&self.nested).contains(&id).then_some(id)
    }

    /// The open options dialog as `ui.inspect` lists a dialog.
    fn inspect_options(&self) -> Option<Value> {
        let id = self.options_id()?.value().to_string();
        let Value::Array(open) = dialogs::inspect(&self.nested) else { return None };
        open.into_iter().find(|dialog| dialog["id"] == id.as_str())
    }

    /// Writes `value` at `key`. `Err` for a key that is no preference or a value of another kind than the
    /// preference holds. Choosing another General unit after Reset Preferences makes OK set the document's units
    /// again.
    fn put(&mut self, key: &str, value: &Value) -> Result<(), String> {
        Self::validate_put(&self.draft, key, value)?;
        self.put_validated(key, value);
        Ok(())
    }

    fn validate_put(draft: &SettingsDraft, key: &str, value: &Value) -> Result<(), String> {
        if !is_known(key) {
            return Err(format!("unknown preference `{key}`"));
        }
        if let Some(old) = draft.get::<Value>(key)
            && std::mem::discriminant(&old) != std::mem::discriminant(value)
        {
            return Err(format!("`{key}` takes a value of another kind than {value}"));
        }
        Ok(())
    }

    fn put_validated(&mut self, key: &str, value: &Value) {
        if key == "unitsGeneral" && self.reset_units.as_ref().is_some_and(|u| value.as_str() != Some(u)) {
            self.reset_units = None;
        }
        self.set_row(key, value);
        self.sync_strings();
    }

    /// Whether the row `key` was changed in the window since it was last read: it was set there
    /// ([`Self::touched`]), or its draft value differs from [`Self::source`]. Numbers compare by value, so `4` and
    /// `4.0` are the same.
    fn edited(&self, key: &str) -> bool {
        if self.touched.contains(key) {
            return true;
        }
        let (now, read) = (self.draft.get::<Value>(key), self.source.get::<Value>(key));
        match (now.as_ref().and_then(Value::as_f64), read.as_ref().and_then(Value::as_f64)) {
            (Some(a), Some(b)) => a != b,
            _ => now != read,
        }
    }

    /// Writes `value` at `key` in the draft and in [`Self::source`]: the row shows a value read from outside the
    /// window, and OK does not write it back.
    fn read(&mut self, key: &str, value: &Value) {
        self.draft.set(key, value);
        self.source.set(key, value);
        self.touched.remove(key);
        if key == "renderThreads" {
            self.render_threads_before_toggle = None;
        }
    }

    fn explicitly_edited(&self, key: &str) -> bool {
        if self.touched.contains(key) {
            return true;
        }
        let (now, opened) = (self.draft.get::<Value>(key), self.opened.get::<Value>(key));
        match (now.as_ref().and_then(Value::as_f64), opened.as_ref().and_then(Value::as_f64)) {
            (Some(a), Some(b)) => a != b,
            _ => now != opened,
        }
    }

    fn read_external(&mut self, key: &str, value: &Value) {
        if self.explicitly_edited(key) {
            // A staged group is merged into the live preferences by prefs.set.
            if !PREF_GROUPS.contains(&key) {
                self.source.set(key, value);
            }
        } else {
            self.read(key, value);
            self.opened.set(key, value);
        }
    }

    /// Shows what changed outside the window since it last read the app, however it changed: the preferences, the open
    /// document's units and the UI-only rows. A row edited in the window keeps the edit. After a reset or an import,
    /// Units ▸ General shows the preference.
    fn follow(&mut self, app: &VectorcraftApp) {
        let prefs = &app.session.prefs;
        let others = other_rows(app, self.reset_units.is_some());
        if self.seen.prefs == *prefs && self.seen.others == others {
            return;
        }
        let before = std::mem::replace(&mut self.seen, Seen { prefs: prefs.clone(), others: others.clone() });
        let (saved, now) = (before.prefs.to_json(), prefs.to_json());
        for (key, value) in now.as_object().into_iter().flatten() {
            if key != "unitsGeneral" && saved.get(key) != Some(value) && self.draft.get::<Value>(key).is_some() {
                self.read_external(key, value);
            }
        }
        for ((key, value), (_, seen)) in others.iter().zip(&before.others) {
            if value != seen {
                self.read_external(key, value);
            }
        }
        // The unit a reset or an import put in the row, as the row shows it now.
        if self.reset_units.is_some() && !self.explicitly_edited("unitsGeneral") {
            self.reset_units = self.draft.get::<String>("unitsGeneral");
        }
        self.sync_strings();
    }

    /// Sets the row `key` in the window, as the user or a reset does.
    fn set_row(&mut self, key: &str, value: &Value) {
        self.draft.set(key, value);
        self.touched.insert(key.to_string());
        if key == "renderThreads" {
            self.render_threads_before_toggle = None;
        }
    }

    /// Reads the draft's text and choice values again, after any write to the draft.
    fn sync_strings(&mut self) {
        self.strings = PREF_SPECS
            .iter()
            .filter(|s| matches!(s.kind, PrefKind::Text | PrefKind::Choice(_)))
            .filter_map(|s| Some((s.key.to_string(), self.draft.get::<String>(s.key)?)))
            .collect();
    }

    /// Writes every pref of `prefs` the draft already holds, as after an import; Units ▸ General then shows the
    /// preference, and OK leaves the open document's units alone unless the row is changed.
    fn refresh(&mut self, prefs: &Value) {
        for (k, v) in prefs.as_object().into_iter().flatten() {
            if self.draft.get::<Value>(k).is_some() {
                self.read(k, v);
                self.opened.set(k, v);
            }
        }
        self.reset_units = self.draft.get::<String>("unitsGeneral");
        self.sync_strings();
    }

    /// Sets every key of `keys` to its default; Units ▸ General among them is then the reset value. A reset that
    /// leaves out Units ▸ General keeps a unit chosen in the window, so OK still sets the document's units.
    fn reset_keys<'k>(&mut self, keys: impl IntoIterator<Item = &'k str>) {
        let defaults = Prefs::default().to_json();
        for key in keys {
            if let Some(v) = defaults.get(key) {
                self.set_row(key, v);
                if key == "unitsGeneral" {
                    self.reset_units = v.as_str().map(str::to_string);
                }
            }
        }
        self.sync_strings();
    }
}

/// The English names of the window's pages: the preference categories, then AI Integrations where agents may use the
/// window (the desktop app with preferences).
fn categories(app: &VectorcraftApp) -> impl Iterator<Item = &'static str> {
    #[cfg(not(target_arch = "wasm32"))]
    let agents = app.agents.is_some().then_some(crate::agents::PAGE_TITLE);
    #[cfg(target_arch = "wasm32")]
    let agents = {
        let _ = app;
        None
    };
    PREF_CATEGORIES.iter().copied().chain([crate::language_packs::PAGE]).chain(agents)
}

/// The agent settings as the AI Integrations page edits them; `None` where the window has no such page.
fn agent_settings(app: &VectorcraftApp) -> Option<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::agents::draft_value(app);
    #[cfg(target_arch = "wasm32")]
    {
        let _ = app;
        None
    }
}

/// Whether `key` is a row of the window: a UI-only field, a preference or a preference group.
fn is_known(key: &str) -> bool {
    UI_FIELDS.iter().any(|f| f.0 == key) || spec(key).is_some() || PREF_GROUPS.contains(&key)
}

/// The on/off preferences that have an effect in the app on this platform, each with its place in the Preferences
/// window: the page, or for one with a control elsewhere its category, and the section's title ("" for none).
pub(crate) fn switches() -> impl Iterator<Item = (&'static PrefSpec, &'static str, &'static str)> {
    let shown = |spec: &PrefSpec| {
        matches!(spec.kind, PrefKind::Bool)
            && !matches!(spec.control, PrefControl::Always(_))
            && model::on_this_platform(spec.key)
            && !(TITLE_BAR_CHOICE && matches!(spec.key, "systemTitleBar" | "appTitleBar"))
            // Only a page that hosts the web version hands files over.
            && (spec.key != "hostSaveInPlace" || cfg!(target_arch = "wasm32"))
    };
    PREF_SPECS.iter().filter(move |spec| shown(spec)).map(|spec| match placement::place(spec.key) {
        Some((page, section)) => (spec, page.id, section.title),
        None => (spec, spec.category, ""),
    })
}

/// Opens the window on `category` (matched ignoring case; General when it names none). OK writes only the rows
/// changed in the window: a setting changed some other way while it is open (a command, a panel menu, a script)
/// keeps its new value, which the window shows ([`PrefsWindow::follow`]). A setting that a held key inverts goes back
/// first, so the window shows its own value.
pub fn open(app: &mut VectorcraftApp, category: Option<&str>) {
    crate::shortcuts::end_held_switches(app);
    crate::original_editor::open(app);
    let mut draft = SettingsDraft::default();
    // One key per preference or group (the flattener presets have commands of their own).
    let mut fields: Map<String, Value> = app.session.prefs.to_json().as_object().cloned().unwrap_or_default();
    fields.retain(|k, _| is_known(k));
    fields.insert("trimInnerStrokeLobes".into(), json!(vectorcraft_render::effects::stroke::trims_inner_lobes_globally()));
    // A restored settings file can hold a Hold Shortcut Delay outside its range: the window shows,
    // and OK sets, the delay in use.
    let saved_delay = fields.get("keyHoldDelay").cloned();
    if saved_delay.is_some() {
        fields.insert("keyHoldDelay".into(), json!(app.session.prefs.key_hold_delay()));
    }
    for (k, v) in &fields {
        draft.set(k, v);
    }
    // Units ▸ General shows (and OK sets) the open document's units.
    let seen = Seen::now(app);
    for (k, v) in &seen.others {
        draft.set(k, v);
    }
    if let Some(agents) = agent_settings(app) {
        draft.set(model::AGENTS_KEY, &agents);
    }
    let selected = category.and_then(|c| categories(app).find(|x| x.eq_ignore_ascii_case(c))).unwrap_or(PREF_CATEGORIES[0]);
    // The saved delay, so OK writes the delay in use in its place.
    let mut source = draft.clone();
    if let Some(saved) = &saved_delay {
        source.set("keyHoldDelay", saved);
    }
    let script_access = script_access::load(app);
    let mut w = PrefsWindow {
        state: PreferencesState::default(),
        opened: draft.clone(),
        source,
        seen,
        draft,
        automatic_threads: controls::automatic_threads(),
        render_threads_before_toggle: None,
        reset_units: None,
        touched: Default::default(),
        nested: DialogHost::new(),
        viewport: None,
        reset_asked: None,
        options_asked: None,
        strings: Default::default(),
        script_access,
        #[cfg(not(target_arch = "wasm32"))]
        agent_setup_copied: None,
        #[cfg(not(target_arch = "wasm32"))]
        outside_folders: Default::default(),
        automated: false,
        given_folders: Default::default(),
        folders_before_pass: None,
        typed: Default::default(),
        templates_default: vectorcraft_engine::cmd::fileio::templates_folder(&vectorcraft_engine::Prefs::default()),
        searching: false,
        leave_for: None,
        searched: false,
        leave: false,
    };
    w.state.selected = selected.to_string();
    w.sync_strings();
    app.prefs = Some(Box::new(w));
}

/// Opens the window on the page of the setting `key` and picks the setting there as a search result is picked.
/// A window that is open keeps its edits. The key must name a setting visible in this window.
pub(crate) fn open_at(app: &mut VectorcraftApp, key: &str) -> Result<(), String> {
    locate(app, key, PreferencesState::pick_result)
}

/// Runs `edit.preferences`: opens the window on the page `category`, or at the row `setting`, as [`open_at`] does, with
/// the keyboard focus on its control when the control can take it. A window that is open keeps its edits, and its search
/// clears for a given page or row, which the search could hide.
pub(crate) fn open_command(app: &mut VectorcraftApp, category: Option<&str>, setting: Option<&str>) -> Result<Value, String> {
    match (category, setting) {
        (Some(_), Some(_)) => return Err("give `category` or `setting`, not both".into()),
        (None, Some(key)) => locate(app, key, PreferencesState::focus_result)?,
        (Some(name), None) => {
            let page = categories(app).find(|page| page.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no category `{name}`"))?;
            match app.prefs.as_deref_mut() {
                Some(w) => {
                    w.state.search.clear();
                    go_to_page(&mut w.state, page);
                }
                None => open(app, Some(page)),
            }
        }
        (None, None) if is_open(app) => {}
        (None, None) => open(app, None),
    }
    Ok(Value::Null)
}

/// Shows the page `page` and drops a move to a row that waits for the next pass. The search text and the message of a
/// failed Apply stay.
fn go_to_page(state: &mut PreferencesState, page: &str) {
    let before = std::mem::take(state);
    state.search = before.search;
    state.scrolled_to = before.scrolled_to;
    state.error = before.error;
    state.pick_page(page);
}

/// Opens the window and has `pick` show the row `key` on its page.
fn locate(app: &mut VectorcraftApp, key: &str, pick: fn(&mut PreferencesState, &str, &str)) -> Result<(), String> {
    let (page, _) = placement::place(key).filter(|_| model::shown_here(app, key)).ok_or_else(|| format!("Preferences has no setting {key}"))?;
    if app.prefs.is_none() {
        open(app, Some(page.id));
    }
    if let Some(w) = app.prefs.as_deref_mut() {
        pick(&mut w.state, page.id, key);
    }
    Ok(())
}

/// One pass of the window, while it is open. The window leaves `app` for the pass so its model can use the app.
pub fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let Some(mut w) = app.prefs.take() else { return };
    // First, so a folder read from the preferences does not count as one the pass sets.
    w.follow(app);
    let automated = app.automation_is_acting();
    w.automated |= automated;
    w.folders_before_pass = automated.then(|| w.folder_values());
    // Rows drawn by `PathSetting` edit the draft directly.
    w.sync_strings();
    w.searching = !w.state.search.trim().is_empty();
    w.searched |= w.searching;
    let mut state = std::mem::take(&mut w.state);
    let out = {
        let mut live = Live { app: &mut *app, w: &mut w };
        // Without an id scope of its own, the window would start afresh when the dialog drawn before it closes.
        ui.push_id("preferences", |ui| {
            PreferencesWindow::new(Bind::bound(&mut state))
                .size(egui::vec2(800.0, 600.0))
                .page_steps()
                .remember(SaveKey::new("vectorcraft.preferences"))
                .show(ui, &mut live)
        })
        .inner
    };
    w.remember_folder_edits();
    w.typed.end_pass(ui.ctx(), automated);
    w.state = state;
    // The pass built its pages before the search field took its first letter or lost its last.
    if w.searching == w.state.search.trim().is_empty() {
        ui.ctx().request_repaint();
    }
    if let Some(moved) = w.leave_for.take()
        && out.closed.is_none()
    {
        // As OK does: a change that is refused keeps the window open and says why.
        let applied = Live { app: &mut *app, w: &mut w }.apply();
        match applied {
            Ok(()) => {
                if let Err(e) = moved::open(app, moved) {
                    app.status(e);
                }
                return;
            }
            Err(e) => w.state.error = Some(e),
        }
    }
    if std::mem::take(&mut w.leave) && out.closed.is_none() {
        (Live { app: &mut *app, w: &mut w }).cancel();
        return;
    }
    if let Some(request) = out.pick_color {
        w.nested.open(ColorPickerDialog::from_request(request).swatch_view(crate::dialogs::color_picker::swatch_view(app)));
    }
    if out.closed.is_none() {
        app.prefs = Some(w);
    }
}

/// OK: validate and apply every preference in the window, then close it. On error nothing changes and the window
/// stays open.
pub fn confirm(app: &mut VectorcraftApp) -> Result<Value, String> {
    let Some(mut w) = app.prefs.take() else { return Err("no dialog open".into()) };
    match (Live { app: &mut *app, w: &mut w }).apply() {
        Ok(()) => Ok(Value::Null),
        Err(e) => {
            app.prefs = Some(w);
            Err(e)
        }
    }
}

/// Cancel: drops the draft and closes the window.
pub(crate) fn cancel(app: &mut VectorcraftApp) {
    if let Some(mut w) = app.prefs.take() {
        (Live { app: &mut *app, w: &mut w }).cancel();
    }
}

/// Shows in the open window what changed outside it: after each command ([`VectorcraftApp::run`]), so its rows are
/// current before the next pass. A row edited there keeps the edit.
pub(crate) fn follow(app: &mut VectorcraftApp) {
    if let Some(mut w) = app.prefs.take() {
        w.follow(app);
        app.prefs = Some(w);
    }
}

/// Sets the preferences in `values` together, which a tool's settings dialog changed, and has the host write the
/// preferences file now. A refused value sets none of them.
pub(crate) fn save(app: &mut VectorcraftApp, values: Map<String, Value>) -> Result<(), String> {
    if values.is_empty() {
        return Ok(());
    }
    app.run("prefs.set", json!({ "values": values }))?;
    snapshot(app);
    app.prefs_changed = true;
    Ok(())
}

/// Whether the window is open.
pub(crate) fn is_open(app: &VectorcraftApp) -> bool {
    app.prefs.is_some()
}

/// The viewport the open window drew in last pass; `None` while it is closed or before its first pass.
pub(crate) fn viewport(app: &VectorcraftApp) -> Option<egui::ViewportId> {
    app.prefs.as_ref().and_then(|w| w.viewport)
}

/// The English name of the category the window shows.
#[cfg(test)]
pub(crate) fn page(app: &VectorcraftApp) -> Option<&str> {
    app.prefs.as_ref().map(|w| w.state.selected.as_str())
}

/// Whether Apply is enabled: the window holds a change it has not applied.
#[cfg(test)]
pub(crate) fn can_apply(app: &mut VectorcraftApp) -> bool {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let Some(mut w) = app.prefs.take() else { return false };
    let differs = Live { app: &mut *app, w: &mut w }.differs();
    app.prefs = Some(w);
    differs
}

/// Apply: applies the window's changes and keeps it open.
#[cfg(test)]
pub(crate) fn apply(app: &mut VectorcraftApp) -> Result<(), String> {
    use craft::ui::patterns::preferences::PreferencesDraft as _;
    let Some(mut w) = app.prefs.take() else { return Err("no dialog open".into()) };
    let r = Live { app: &mut *app, w: &mut w }.apply();
    app.prefs = Some(w);
    r
}

/// The language the draft chooses, so a change shows before OK; `None` while the window is closed.
pub(crate) fn draft_language(app: &VectorcraftApp) -> Option<crate::i18n::Lang> {
    let code = app.prefs.as_ref()?.draft.get::<String>("interfaceLanguage")?;
    Some(crate::i18n::Lang::from_pref(&code))
}

/// The Direction the draft chooses (`uiDirection`), so a change shows before OK; `None` while the window is closed.
pub(crate) fn draft_direction(app: &VectorcraftApp) -> Option<String> {
    app.prefs.as_ref()?.draft.get::<String>("uiDirection")
}

/// The draft as JSON, plus `__category`, `__search` and General › Script File Access's rows and error
/// (`__scriptAccess`, `__scriptAccessError`, each script and path named as `script.grants` names it to the request
/// being served); `None` while the window is closed.
pub(crate) fn fields(app: &VectorcraftApp) -> Option<Map<String, Value>> {
    let w = app.prefs.as_ref()?;
    let mut fields = w.draft.to::<Map<String, Value>>().unwrap_or_default();
    fields.insert("__category".into(), json!(w.state.selected));
    fields.insert("__search".into(), json!(w.state.search));
    script_access::inspect(w.script_access.as_ref(), &mut fields);
    Some(fields)
}

/// Sets one field as the user editing it would.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn set_field(app: &mut VectorcraftApp, key: &str, value: Value) -> Result<(), String> {
    set_fields(app, &[(key.to_string(), value)])
}

/// Checks every field before changing the window, including its navigation state. A preference takes the values that
/// `prefs.set` takes ([`validate`]): a menu's choice by its id or its label, and a number within its range.
/// `invertTextSelection` cannot be turned on in a window that cannot invert colors.
pub(crate) fn set_fields(app: &mut VectorcraftApp, fields: &[(String, Value)]) -> Result<(), String> {
    if fields.is_empty() {
        return Ok(());
    }
    let w = app.prefs.as_ref().ok_or("no dialog open")?;
    let mut draft = w.draft.clone();
    let mut checked = Vec::with_capacity(fields.len());
    for (key, value) in fields {
        let mut parsed = None;
        let text = match key.as_str() {
            "__category" => {
                let name = value.as_str().ok_or("`__category` takes text")?;
                Some(categories(app).find(|c| c.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no category `{name}`"))?)
            }
            "__search" => Some(value.as_str().ok_or("`__search` takes text")?),
            _ => {
                if spec(key).is_some() {
                    let checked = validate(key, value)?;
                    if key == "invertTextSelection" && checked == Value::Bool(true) && app.services.invert_triangles.is_none() {
                        return Err(tl!("This window cannot invert the colors under selected text.").to_string());
                    }
                    parsed = Some(checked);
                }
                let value = parsed.as_ref().unwrap_or(value);
                PrefsWindow::validate_put(&draft, key, value)?;
                draft.set(key, value);
                None
            }
        };
        checked.push((text, parsed));
    }
    let automated = app.automation_is_acting();
    let w = app.prefs.as_mut().ok_or("no dialog open")?;
    for ((key, value), (text, parsed)) in fields.iter().zip(checked) {
        match (key.as_str(), text) {
            ("__category", Some(category)) => go_to_page(&mut w.state, category),
            ("__search", Some(search)) => w.state.search = search.to_string(),
            _ => {
                w.put_validated(key, parsed.as_ref().unwrap_or(value));
                if automated {
                    w.remember_folder_field(key, value);
                }
            }
        }
    }
    Ok(())
}

/// Asks whether to reset the preferences, as the Reset Preferences button does. OK puts every default in the
/// draft; nothing is applied until OK in Preferences.
#[cfg(test)]
pub(crate) fn ask_reset(app: &mut VectorcraftApp) {
    if let Some(w) = app.prefs.as_mut() {
        ask(w);
    }
}

/// The Reset question over `w`, once.
fn ask(w: &mut PrefsWindow) {
    if w.reset_asked.is_some_and(|id| w.nested.stack().contains(id)) {
        return;
    }
    let question = StandardPrompt::custom(tl!("Reset all preferences to their defaults?"))
        .paragraph(tl!("The defaults are applied when you click OK in Preferences. Cancel there keeps your current preferences."))
        .button(PromptChoice::Proceed, tl!("OK"))
        .button(PromptChoice::Cancel, tl!("Cancel"));
    w.reset_asked = Some(w.nested.open(question));
}

/// Answers the Reset question as the button `choice` would; false when the question is not asked.
pub(crate) fn answer_reset(app: &mut VectorcraftApp, choice: PromptChoice) -> bool {
    let Some(ctx) = app.ui_ctx.clone() else { return false };
    let Some(mut w) = app.prefs.take() else { return false };
    let asked = w.reset_asked;
    if let Some(id) = asked {
        if choice == PromptChoice::Cancel {
            w.nested.cancel_by_id(&ctx, id);
        } else {
            if let Some(prompt) = w.nested.get_mut::<StandardPrompt>() {
                prompt.set_choice(choice);
            }
            w.nested.confirm_by_id(&ctx, id);
        }
    }
    (Live { app: &mut *app, w: &mut w }).take_answers();
    app.prefs = Some(w);
    asked.is_some()
}

/// The options dialog a row opened over the window, as `ui.inspect` lists a dialog; `None` when none is open.
pub(crate) fn inspect_options(app: &VectorcraftApp) -> Option<Value> {
    app.prefs.as_ref()?.inspect_options()
}

/// The id of the options dialog a row opened over the window; `None` when none is open.
pub(crate) fn options_id(app: &VectorcraftApp) -> Option<DialogId> {
    app.prefs.as_ref()?.options_id()
}

/// Whether the options dialog open over the window has a Reset to run; `None` when none is open.
pub(crate) fn can_reset_options(app: &VectorcraftApp) -> Option<bool> {
    let w = app.prefs.as_ref()?;
    Some(w.nested.can_reset_by_id(w.options_id()?))
}

/// Resets the options dialog open over the window. `None` when none is open, `Some(false)` when it has nothing to reset.
pub(crate) fn reset_options(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<bool> {
    let w = app.prefs.as_mut()?;
    let id = w.options_id()?;
    Some(w.nested.reset_by_id(ctx, id))
}

/// Whether an options dialog is still over Preferences, including while its accepted OK closes it.
pub(crate) fn options_open(app: &VectorcraftApp) -> bool {
    app.prefs.as_ref().is_some_and(|w| w.options_asked.as_ref().is_some_and(|asked| w.nested.stack().contains(asked.id)))
}

/// Runs a `ui.dialog.*` request on the options dialog open over the window. Its OK applies the options and returns
/// the form's or the command's refusal as an error, with the dialog left open.
pub(crate) fn options_method(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, p: &Value) -> Result<Value, String> {
    let mut w = app.prefs.take().ok_or("Preferences is closed")?;
    let result = (|| {
        let id = w.options_id().ok_or("no options dialog is open")?;
        let keys: &[&str] = if method == "ui.dialog.set" { &["dialog", "field", "value", "fields", "action"] } else { &["dialog"] };
        let mut params = Params(p).only(None, keys)?;
        params["dialog"] = json!(id.value().to_string());
        let action = params.as_object_mut().and_then(|obj| obj.remove("action"));
        let answer = match action.as_ref().map(Value::as_str) {
            None => None,
            Some(Some("confirm")) => Some("ui.dialog.confirm"),
            Some(Some("cancel")) => Some("ui.dialog.cancel"),
            Some(_) => return Err("`action` must be confirm or cancel".into()),
        };
        let run = |w: &mut PrefsWindow, method: &str, params: &Value| -> Result<Value, String> {
            dialogs::dialog_method(&mut w.nested, ctx, method, params).ok_or("unknown dialog method")?
        };
        let result = if let Some(answer) = answer {
            if ["field", "value", "fields"].iter().any(|key| params.get(*key).is_some()) {
                run(&mut w, method, &params)?;
            }
            let dialog = w.inspect_options();
            let result = run(&mut w, answer, &json!({"dialog": params["dialog"]}))?;
            json!({"dialog": dialog, "result": result})
        } else {
            let result = run(&mut w, method, &params)?;
            if method == "ui.dialog.set" { w.inspect_options().unwrap_or(Value::Null) } else { result }
        };
        if let Some(verdict) = (Live { app: &mut *app, w: &mut w }).take_options_answer() {
            verdict?;
        }
        Ok(result)
    })();
    app.prefs = Some(w);
    result
}

/// Export Preferences…: the applied preferences (`prefs.export`) go to a file picked in a save
/// dialog (the web downloads it). Changes in the window not yet applied with OK are not in it.
fn export_preferences(app: &mut VectorcraftApp) {
    // PLAN: assumed fl.A21 `save_command_output_named(app, id, name, params, then)` returning `Result<Value, String>`.
    let name = crate::io::dated_settings_filename("VectorCraft Preferences", "json");
    let r = crate::io::save_command_output_named(app, "prefs.export", &name, json!({}), |_, _| Ok(Value::Null));
    if let Err(e) = r
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// Import Preferences…: the preferences in a file picked in an open dialog are applied (`prefs.import`), and the
/// window shows them ([`imported`]). On an error nothing changes and the status bar says why.
fn import_preferences(app: &mut VectorcraftApp) {
    let request = PickRequest::open("preferences").filter("Preferences", &["json"]);
    file_asks::ask(app, request, Owner::Free, |app, picked| {
        let params = match picked {
            Picked::Paths(paths) => {
                let Some(path) = paths.first() else { return Ok(Value::Null) };
                json!({ "path": path.to_string_lossy() })
            }
            Picked::Contents(files) => {
                let Some((_, bytes)) = files.into_iter().next() else { return Ok(Value::Null) };
                // Match prefs.import's file cap before allocating its JSON text parameter.
                if bytes.len() > 1 << 20 {
                    return Err("The preferences file is larger than 1 MB".into());
                }
                let data = String::from_utf8(bytes).map_err(|_| "The preferences file is not valid UTF-8")?;
                json!({ "data": data })
            }
            _ => return Ok(Value::Null),
        };
        match app.run("prefs.import", params) {
            Ok(reply) => {
                let has_warnings = reply["warnings"].as_array().is_some_and(|warnings| !warnings.is_empty());
                if !has_warnings {
                    app.status("Preferences imported.");
                }
            }
            Err(e) => app.status(e),
        }
        Ok(Value::Null)
    });
}

/// After `prefs.import`: the preferences are saved with the UI state, Enable Touch Workspace takes
/// effect when the import changed it from `touch_workspace`, and an open Preferences window shows
/// the imported values.
pub(crate) fn imported(app: &mut VectorcraftApp, touch_workspace: bool) {
    snapshot(app);
    app.prefs_changed = true;
    if app.session.prefs.touch_workspace != touch_workspace {
        crate::workspaces::sync_touch_workspace(app, app.touch_screen);
    }
    let prefs = app.session.prefs.to_json();
    if let Some(w) = app.prefs.as_mut() {
        w.refresh(&prefs);
    }
}

/// Sets the on/off preference `key` for a command outside the window: it is saved with the UI state, and an open
/// Preferences window shows the new value unless its row was edited there.
pub(crate) fn set_by_command(app: &mut VectorcraftApp, key: &str, on: bool) -> Result<(), String> {
    app.run("prefs.set", json!({ "key": key, "value": on }))?;
    snapshot(app);
    Ok(())
}

/// Sets the on/off preference `key` to `on` from a control outside the window: the host is asked to save it, as OK in
/// the window asks, and an open window shows it unless the person changed that row there.
pub(crate) fn save_switch(app: &mut VectorcraftApp, key: &str, on: bool) -> Result<(), String> {
    set_by_command(app, key, on)?;
    app.prefs_changed = true;
    Ok(())
}

/// The default of each UI-only row ([`UI_FIELDS`]), by key. Enable Contextual Task Bar takes the value the current
/// workspace was saved with, so a reset leaves the workspace as it was saved.
fn default_ui_fields(ui: &crate::UiState) -> [(&'static str, bool); 3] {
    let first = crate::UiState::default();
    let task_bar = crate::workspaces::saved_task_bar(ui);
    [("__smartGuides", first.view.smart_guides), ("__snapToGrid", first.view.snap_to_grid), ("__taskBar", task_bar)]
}

/// After `prefs.reset`, alone or as a batch step, of every category or of one: the UI-only rows ([`UI_FIELDS`]) and
/// the Edit Original app of the categories it reset take their defaults too, and an open Preferences window shows
/// the reset values. Returns whether any reset was pending.
pub(crate) fn apply_prefs_resets(app: &mut VectorcraftApp) -> bool {
    let mut w = app.prefs.take();
    let any = apply_prefs_resets_to(app, w.as_deref_mut());
    if app.prefs.is_none() {
        app.prefs = w;
    }
    any
}

/// [`apply_prefs_resets`] with the open window `w`, which is out of `app` while it draws or applies.
fn apply_prefs_resets_to(app: &mut VectorcraftApp, mut w: Option<&mut PrefsWindow>) -> bool {
    let resets = app.session.take_prefs_resets();
    if resets.is_empty() {
        return false;
    }
    let in_reset = |category: &str| resets.iter().any(|r| r.is_none_or(|c| c == category));
    for (key, value) in default_ui_fields(&app.ui) {
        if !UI_FIELDS.iter().any(|&(k, c, _)| k == key && in_reset(c)) {
            continue;
        }
        match key {
            "__smartGuides" => options::set_shared_switch(&mut app.ui, "smartGuides", value),
            "__snapToGrid" => options::set_shared_switch(&mut app.ui, "snapToGrid", value),
            _ => app.ui.task_bar = value,
        }
        // The window shows the reset row, so OK keeps it.
        if let Some(w) = w.as_deref_mut() {
            w.read_external(key, &json!(value));
        }
    }
    let window_open = w.is_some();
    // And the reset preferences, the groups with a reset of every category; Units ▸ General then leaves the open
    // document's units alone on OK.
    if let Some(w) = w {
        let every = resets.contains(&None);
        let prefs = app.session.prefs.to_json();
        for (k, v) in prefs.as_object().into_iter().flatten() {
            let reset = spec(k).map_or(every && PREF_GROUPS.contains(&k.as_str()), |s| in_reset(s.category));
            if reset && w.draft.get::<Value>(k).is_some() {
                let edited = w.explicitly_edited(k);
                w.read_external(k, v);
                if k == "unitsGeneral" && !edited {
                    w.reset_units = v.as_str().map(str::to_string);
                }
            }
        }
        w.sync_strings();
    }
    // The Edit Original row shows the app's Edit Original choice.
    if spec("editOriginalSystemDefaults").is_some_and(|s| in_reset(s.category)) {
        let before = app.ui.original_editor.clone();
        crate::original_editor::reset_saved(app, window_open);
        app.prefs_changed |= before != app.ui.original_editor;
    }
    true
}

#[cfg(test)]
mod tests;
