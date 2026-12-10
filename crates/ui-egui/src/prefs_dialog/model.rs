//! The Preferences window's model: the pages and rows built from the engine's preference table, and what OK, Apply
//! and Cancel do with the draft.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

// PLAN: assumed import paths through the `craft_ui` facade, as in `prefs_dialog.rs`.
use craft::host::{PickKind, PickRequest};
use craft::theme::Rgba;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::{SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::patterns::preferences::{GroupSpec, PageSpec, PathSetting, PrefValue, PreferencesDraft, PreferencesModel, RowKind, RowSpec};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft_gpu_device::{AdapterKey, Candidate, Preference};
use serde_json::{Map, Value, json};
use vectorcraft_engine::Prefs;
use vectorcraft_engine::cmd::prefscmds::{PREF_CATEGORIES, PREF_SPECS, PrefKind, PrefSpec, folder_check, spec};

use super::{APP_TITLE_BAR_SHOWN, PrefsWindow, UI_FIELDS, descriptions, script_access};
use crate::VectorcraftApp;
use crate::i18n::{Lang, LangExt as _};
use craft::color_ui::ui::ColorPickerDialog;
use craft::ui::dialog::{DialogResult, PromptChoice, StandardPrompt};

/// The pixel size every point-stored length field of this port uses.
const PIXELS_PER_INCH: f64 = 72.0;

/// The preferences that a dialog's Don't Show Again box turns off, one per dialog; General › Reset All Warning
/// Dialogs turns each of them back on. The button follows the last one's row.
pub(super) const WARNING_DIALOGS: &[&str] = &["showExternalScriptWarning"];

/// The row key of the Reset All Warning Dialogs button.
const RESET_WARNINGS_KEY: &str = "resetWarningDialogs";

/// The draft key of the agent settings of Preferences › AI Integrations (`prefs.agents`).
pub(super) const AGENTS_KEY: &str = "integrations";

/// Preferences › AI Integrations: the framework's Agents page over the agent settings in the draft. With the suite's
/// `AI-MCP` flag the ArtCraft Launcher's switch decides and the page shows the link, the folders and the closed-app
/// choice. Without it, Let AI agents use this window ([`crate::agents::CONNECT_AGENTS`], VectorCraft's own consent)
/// comes first, under a line that says what it does, then the page's Allow Agent Control (a veto either way) and
/// Control Port. A pass driven by the agent link or the control channel (a simulated click or key) changes none of
/// them: an agent can't grant itself access. Returns whether the draft changed.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page(live: &mut Live<'_>, ui: &mut egui::Ui) -> bool {
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _};
    use craft::ui::display::{Shade, Text};
    let Some((status, mcp_flag)) = crate::agents::page_state(live.app) else { return false };
    let before = live.w.draft.get::<Value>(AGENTS_KEY);
    let mut changed = false;
    if !mcp_flag {
        Text::new(tl!(
            "While Let AI agents use this window and Allow Agent Control are on, AI apps on this computer can use this window through vectorcraft-cli mcp. Agents open and save files only in their agent folders, by default Documents/ArtCraft/Agents/VectorCraft."
        ))
        .shade(Shade::Muted)
        .show(ui);
        let key = format!("{AGENTS_KEY}.{}", crate::agents::CONNECT_AGENTS);
        let on = live.w.draft.get::<bool>(&key).unwrap_or(false);
        if let Some(next) =
            Checkbox::new(Bind::given(on)).label(tl!("Let AI agents use this window")).show(ui).value().copied().filter(|next| *next != on)
        {
            live.w.draft.set(&key, &next);
            changed = true;
        }
    }
    changed |= craft::automation::ui::agents::AgentsPage::new(AGENTS_KEY, &mut live.w.draft, &status).mcp_flag(mcp_flag).show(ui).changed;
    if changed && live.app.automation_is_acting() {
        if let Some(before) = before {
            live.w.draft.set(AGENTS_KEY, &before);
        }
        return false;
    }
    changed
}

/// Turns the warning preferences `keys` back on in the draft, as Reset All Warning Dialogs does; OK or Apply writes
/// them.
pub(super) fn reset_warning_dialogs(w: &mut PrefsWindow, keys: &[&str]) {
    for key in keys {
        w.set_row(key, &json!(true));
    }
}

/// The model of the open window: the app, and the window taken out of it for the pass.
pub(super) struct Live<'a> {
    pub(super) app: &'a mut VectorcraftApp,
    pub(super) w: &'a mut PrefsWindow,
}

/// `text` as a string that lives for the process, once per distinct text: rows borrow their help and search text,
/// and a row's help joins translated notes, so it has no owner to borrow from. The set is bounded by the notes and
/// descriptions in the catalogs.
fn intern(text: String) -> &'static str {
    static POOL: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&known) = pool.get(text.as_str()) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    pool.insert(leaked);
    leaked
}

/// The unit a preference's `unit` text counts, when the framework has a kind for it.
fn counted(unit: &str) -> Option<UnitKind> {
    match unit {
        "°" => Some(UnitKind::Degrees),
        "pt" => Some(UnitKind::Points),
        "px" => Some(UnitKind::Pixels),
        "%" => Some(UnitKind::Percent),
        "min" => Some(UnitKind::Minutes),
        _ => None,
    }
}

/// The note under a setting the desktop app reads once, when it starts.
fn applies_at_start() -> String {
    tl!("Applies the next time VectorCraft starts.").to_string()
}

/// One choice has a stable, structured preference as its id, never an enumeration index.
struct GraphicsOption {
    id: String,
    label: String,
    backend: Option<String>,
    enabled: bool,
}

/// The window owns the strings the native choice borrows. Hardware comes only from the app's
/// startup snapshot; building or editing Preferences never enumerates adapters.
pub(super) struct GraphicsChoices {
    adapters: Vec<Candidate>,
    options: Vec<GraphicsOption>,
    selected: String,
    saved: Option<GraphicsOption>,
    fallback: Option<&'static str>,
}

fn graphics_id(preference: &Preference) -> String {
    json!(preference).to_string()
}

fn adapter_label(key: &AdapterKey) -> String {
    let mut parts = vec![key.name.clone()];
    if key.vendor != 0 || key.device != 0 {
        parts.push(format!("{:04x}:{:04x}", key.vendor, key.device));
    }
    if !key.pci_bus_id.is_empty() {
        parts.push(key.pci_bus_id.clone());
    }
    if !key.driver.is_empty() {
        parts.push(key.driver.clone());
    }
    parts.join(" / ")
}

impl GraphicsChoices {
    pub(super) fn new(adapters: &[Candidate]) -> Self {
        let mut options: Vec<GraphicsOption> =
            [(Preference::Auto, "Automatic"), (Preference::LowPower, "Low Power"), (Preference::Software, "Software")]
                .into_iter()
                .map(|(preference, label)| GraphicsOption { id: graphics_id(&preference), label: label.into(), backend: None, enabled: true })
                .collect();
        let mut listed: Vec<GraphicsOption> = Vec::new();
        for candidate in adapters {
            let key = AdapterKey::of(candidate);
            let id = graphics_id(&Preference::Adapter(key.clone()));
            // A driver can list the same saved identity twice. One usable entry makes it offered.
            if let Some(option) = listed.iter_mut().find(|option| option.id == id) {
                option.enabled |= candidate.usable;
            } else {
                listed.push(GraphicsOption { id, label: adapter_label(&key), backend: Some(key.backend), enabled: candidate.usable });
            }
        }
        listed.sort_by(|a, b| (&a.backend, &a.label, &a.id).cmp(&(&b.backend, &b.label, &b.id)));
        options.extend(listed);
        Self { adapters: adapters.to_vec(), options, selected: graphics_id(&Preference::Auto), saved: None, fallback: None }
    }

    pub(super) fn sync(&mut self, preference: &Preference) {
        self.selected = graphics_id(preference);
        self.saved = None;
        self.fallback = match preference {
            Preference::Adapter(key) => {
                let available = self.adapters.iter().any(|candidate| candidate.usable && key.matches(candidate));
                // Older keys can omit bus/driver fields. Keep their exact value visible instead of
                // silently rewriting it to a current list entry, or calling a matching key missing.
                if !self.options.iter().any(|option| option.id == self.selected) {
                    self.saved = Some(GraphicsOption {
                        id: self.selected.clone(),
                        label: adapter_label(key),
                        backend: Some(key.backend.clone()),
                        enabled: available,
                    });
                }
                (!available).then_some("The saved graphics adapter is unavailable. Automatic will be used until it is available.")
            }
            Preference::Software if !self.adapters.iter().any(|candidate| candidate.usable && candidate.is_software()) => {
                Some("No software graphics adapter is available. Automatic will be used.")
            }
            _ => None,
        };
    }

    fn entries(&self) -> Vec<Entry<&str>> {
        let mut entries = Vec::new();
        let mut backend = None;
        for option in &self.options {
            if option.backend.as_deref() != backend {
                backend = option.backend.as_deref();
                if let Some(name) = backend {
                    entries.push(Entry::heading(
                        match name {
                            "dx12" => "Direct3D 12",
                            "vulkan" => "Vulkan",
                            "metal" => "Metal",
                            "gl" => "OpenGL",
                            _ => name,
                        }
                        .to_owned(),
                    ));
                }
            }
            let label = if option.backend.is_none() { tl!(option.label.as_str()).to_string() } else { option.label.clone() };
            entries.push(Entry::new(option.id.as_str(), label).enabled(option.enabled));
        }
        if let Some(saved) = &self.saved {
            entries.push(Entry::heading(tl!("Saved graphics adapter")));
            entries.push(Entry::new(saved.id.as_str(), saved.label.clone()).enabled(saved.enabled));
        }
        entries
    }

    fn picked(&self, id: &str) -> Option<Value> {
        self.options.iter().chain(self.saved.iter()).find(|option| option.enabled && option.id == id)?;
        serde_json::from_str(id).ok()
    }
}

/// The groups of a page, one per run of equal sections.
struct Groups<'a> {
    groups: Vec<GroupSpec<'a>>,
    last: Option<&'static str>,
}

impl<'a> Groups<'a> {
    fn add(&mut self, section: &'static str, row: RowSpec<'a>) {
        if self.last != Some(section) {
            self.groups.push(GroupSpec::new((!section.is_empty()).then(|| tl!(section)), Vec::new()));
            self.last = Some(section);
        }
        if let Some(group) = self.groups.last_mut() {
            group.rows.push(row);
        }
    }
}

impl Live<'_> {
    fn bool_of(&self, key: &str) -> bool {
        self.w.draft.get::<bool>(key).unwrap_or(false)
    }

    fn num_of(&self, key: &str) -> Option<f64> {
        self.w.draft.get::<f64>(key)
    }

    fn text_of(&self, key: &str) -> &str {
        self.w.strings.get(key).map_or("", String::as_str)
    }

    /// Is one of the Units (General, Stroke, Type, East Asian Type) Picas?
    fn picas_in_use(&self) -> bool {
        ["unitsGeneral", "unitsStroke", "unitsType", "unitsAsianType"].iter().any(|k| self.text_of(k) == vectorcraft_doc::Unit::Picas.key())
    }

    /// Whether the row `key` acts now: a setting that works only while another allows it is dimmed otherwise.
    fn enabled(&self, key: &str) -> bool {
        match key {
            // These settings are saved for compatibility while their features are unavailable.
            "scratchPrimary" | "scratchSecondary" | "copyAicb" | "aicbMode" => false,
            // Only tells points from picas: dimmed unless a unit is Picas.
            "numbersWithoutUnitsArePoints" => self.picas_in_use(),
            // Replaces the tool tips: dimmed while Show Tool Tips is off.
            "showToolCards" => self.bool_of("showToolTips"),
            "animatedZoom" => self.bool_of("gpuPerformance"),
            // Draws the samples that Enable in-menu font previews shows.
            "fontSamplesOnWhite" => self.bool_of("fontPreview"),
            "keyHoldDelay" => self.bool_of("holdShortcuts"),
            // VECTORCRAFT_TITLEBAR chooses the frame while it is set.
            "systemTitleBar" => !self.app.titlebar_from_env,
            // System Title Bar and VECTORCRAFT_TITLEBAR take precedence over it.
            "appTitleBar" => !self.app.titlebar_from_env && !self.bool_of("systemTitleBar"),
            // The Classic colour scheme has its own accent.
            "uiAccent" => crate::theme::Scheme::parse(self.text_of("uiColorScheme")).unwrap_or_default() == crate::theme::Scheme::Modern,
            "editOriginal" => !self.bool_of("editOriginalSystemDefaults"),
            _ => true,
        }
    }

    /// Whether this platform shows the row `key`.
    fn visible(&self, key: &str) -> bool {
        match key {
            // macOS always has the system's title bar, the web has none.
            "systemTitleBar" => cfg!(all(not(target_arch = "wasm32"), not(target_os = "macos"))),
            "appTitleBar" => APP_TITLE_BAR_SHOWN,
            "linuxDisplayServer" => cfg!(target_os = "linux"),
            // The macOS menu bar is the system's, and Alt (Option) does not reach it.
            "altSelectsMenuBar" => !cfg!(target_os = "macos"),
            "monitorProfileDisplay" | "lowLatencyDrawing" | "gpuPreference" => !cfg!(target_arch = "wasm32"),
            // Only where the session keeps script grants: not without a settings folder, and not on the web.
            script_access::KEY => self.w.script_access.is_some(),
            "editOriginal" => self.app.services.check_application.is_some() && self.app.services.open_in_application.is_some(),
            _ => true,
        }
    }

    /// The notes drawn under the row `key`, in order.
    fn notes(&self, key: &str) -> Vec<String> {
        let from_env = self.app.titlebar_from_env;
        match key {
            "systemTitleBar" => {
                let mut notes = Vec::new();
                // The window's decorations are chosen once, when the app starts. On Linux and the BSDs the note is
                // under the next row, which also applies at the next start.
                if !APP_TITLE_BAR_SHOWN {
                    notes.push(applies_at_start());
                }
                // Where the desktop draws the frame, its title bar stays with this option on or off until
                // VectorCraft Title Bar on Every Desktop is turned on.
                if APP_TITLE_BAR_SHOWN && self.app.desktop_keeps_frame && !from_env && !self.bool_of("appTitleBar") {
                    notes.push(
                        tl!(
                            "This desktop draws the window's title bar with this option on or off while VectorCraft Title Bar on Every Desktop is off."
                        )
                        .to_string(),
                    );
                }
                notes
            }
            "appTitleBar" => {
                let mut notes = Vec::new();
                if self.bool_of("systemTitleBar") && !from_env {
                    notes.push(tl!("System Title Bar takes precedence over this option while it is on.").to_string());
                }
                notes.push(if from_env {
                    tl!("The VECTORCRAFT_TITLEBAR environment variable chooses the title bar while it is set.").to_string()
                } else {
                    applies_at_start()
                });
                notes
            }
            "gpuPreference" => {
                let mut notes = vec![applies_at_start()];
                if let Some(note) = self.w.graphics.fallback {
                    notes.push(tl!(note).to_string());
                }
                notes
            }
            "lowLatencyDrawing" => vec![applies_at_start()],
            "linuxDisplayServer" => vec![
                applies_at_start(),
                // Many Wayland desktops give a drawing tablet's pen to the window only through XWayland (#2028).
                tl!("If a drawing tablet's pen doesn't draw, choose an X11 (XWayland) option.").to_string(),
            ],
            "monitorProfileDisplay" => vec![self.app.display_profile.note(self.bool_of(key))],
            _ => Vec::new(),
        }
    }

    /// A row's help: its notes, then the setting's sentence, one paragraph each.
    fn help(&self, key: &str) -> Option<&'static str> {
        let mut paragraphs = self.notes(key);
        paragraphs.extend(descriptions::description(key).map(|d| tl!(d).to_string()));
        (!paragraphs.is_empty()).then(|| intern(paragraphs.join("\n")))
    }

    /// The row `key`: its label, search text, help and state.
    fn row<'s>(&'s self, key: &'s str, label: &'static str, english: &'static str, kind: RowKind<'s>) -> RowSpec<'s> {
        let row = RowSpec::new(key, label, kind).keywords(intern(format!("{english} {key}"))).visible(self.visible(key)).enabled(self.enabled(key));
        match self.help(key) {
            Some(help) => row.help(help),
            None => row,
        }
    }

    /// The row of the preference `sp`.
    fn spec_row(&self, sp: &'static PrefSpec) -> RowSpec<'_> {
        let key = sp.key;
        let label = tl!(sp.label);
        let custom = |label: &'static str| self.row(key, label, sp.label, RowKind::Custom);
        let kind = match sp.kind {
            PrefKind::Bool => RowKind::Bool(self.bool_of(key)),
            PrefKind::Num { .. } | PrefKind::Int { .. } if matches!(key, "uiScaling" | "anchorSize") => return custom(label),
            PrefKind::Num { min, max, unit } => {
                let field = RowKind::float(self.num_of(key).unwrap_or(min), min..=max, 3);
                match counted(unit) {
                    Some(kind) => field.counting(kind),
                    None if !unit.is_empty() => field.unit_text(tl!(unit)),
                    None => field,
                }
            }
            PrefKind::Length { min, max, measure } => {
                // In the window's own Units choice, so a change there shows right away.
                let shown = crate::canvas::rulers::unit_kind(vectorcraft_doc::Unit::named(self.text_of(measure.pref_key())).unwrap_or_default());
                let lengths = LengthUnits::new(UnitKind::Points, shown, PIXELS_PER_INCH);
                let lengths = crate::fields::bare_points(lengths, self.app.session.prefs.numbers_without_units_are_points);
                RowKind::length(self.num_of(key).unwrap_or(min), min..=max, lengths)
            }
            PrefKind::Int { min, max } => RowKind::int(self.w.draft.get::<i64>(key).unwrap_or(min), min..=max),
            PrefKind::GpuPreference => RowKind::choice(&self.w.graphics.selected, self.w.graphics.entries()),
            PrefKind::Choice(opts) => {
                let value = opts.iter().find(|o| o.0 == self.text_of(key)).map_or("", |o| o.0);
                RowKind::choice(value, opts.iter().map(|o| Entry::new(o.0, tl!(o.1))).collect())
            }
            PrefKind::Color => {
                let hex = self.w.draft.get::<String>(key).unwrap_or_default();
                RowKind::Color(Rgba::from_hex(&hex).unwrap_or(Rgba::BLACK))
            }
            PrefKind::Text if key == "interfaceLanguage" => {
                // `auto` plus every registered language, by its own name.
                let options: Vec<Entry<&str>> = std::iter::once(Entry::new("auto", tl!("Auto")))
                    .chain(Lang::for_picker().into_iter().map(|l| Entry::new(l.code(), l.name())))
                    .collect();
                let value = Lang::for_picker().into_iter().map(Lang::code).find(|c| c.eq_ignore_ascii_case(self.text_of(key))).unwrap_or("auto");
                RowKind::choice(value, options)
            }
            // File Handling › Data Recovery › Folder and Plug-ins & Scratch Disks › Additional Plug-ins Folder:
            // typed, or picked where the host has a folder picker (not on the web).
            PrefKind::Text if folder_check(key).is_some() && crate::file_asks::can(self.app, PickKind::Folder) => {
                return self.row(key, "", sp.label, RowKind::Custom);
            }
            PrefKind::Text => RowKind::Text(self.text_of(key)),
        };
        self.row(key, label, sp.label, kind)
    }

    /// The page of the English category `cat`: the UI-only rows, then the preferences, in sections.
    fn page(&self, cat: &'static str) -> PageSpec<'_> {
        let mut groups = Groups { groups: Vec::new(), last: None };
        for &(key, category, label) in UI_FIELDS.iter().filter(|f| f.1 == cat) {
            let _ = category;
            groups.add("", self.row(key, tl!(label), label, RowKind::Bool(self.bool_of(key))));
        }
        for sp in PREF_SPECS.iter().filter(|s| s.category == cat) {
            groups.add(sp.section, self.spec_row(sp));
            if sp.key == "editOriginalSystemDefaults" {
                groups.add(sp.section, self.row("editOriginal", "", "Edit Original with PhotoCraft", RowKind::Custom));
            }
            if sp.key == "showExternalScriptWarning" {
                let english = "Script File Access revoke read write file folder";
                groups.add(sp.section, self.row(script_access::KEY, tl!("Script File Access"), english, RowKind::CustomRows));
            }
            if WARNING_DIALOGS.last() == Some(&sp.key) {
                let english = "Reset All Warning Dialogs don't show again";
                groups.add(sp.section, self.row(RESET_WARNINGS_KEY, "", english, RowKind::Custom));
            }
        }
        if cat == PREF_CATEGORIES[0] {
            let tools = self.row("prefsFile", "", "export import reset preferences", RowKind::Custom);
            groups.add("", tools);
        }
        // The id is the English category (the window's `selected`, `prefs_dialog::page`).
        let mut page = PageSpec::new(cat, tl!(cat), Vec::new());
        page.groups = groups.groups;
        page
    }

    /// Sets every key of the draft to its default, the UI-only rows ([`UI_FIELDS`]) included, as the answered
    /// Reset question does.
    fn reset_all(&mut self) {
        let keys: Vec<String> =
            Prefs::default().to_json().as_object().into_iter().flatten().map(|(k, _)| k.clone()).filter(|k| super::is_known(k)).collect();
        self.w.reset_keys(keys.iter().map(String::as_str));
        self.reset_ui_rows(|_| true);
        crate::original_editor::reset(self.app);
    }

    /// Sets the UI-only rows of the categories `reset` names to their defaults.
    fn reset_ui_rows(&mut self, reset: impl Fn(&str) -> bool) {
        for (key, value) in super::default_ui_fields(&self.app.ui) {
            if UI_FIELDS.iter().any(|&(k, c, _)| k == key && reset(c)) {
                self.w.set_row(key, &json!(value));
            }
        }
    }

    /// The answers of the dialogs the window opened: the Reset question and the colour picker.
    pub(super) fn take_answers(&mut self) {
        if let Some(id) = self.w.reset_asked
            && let Some(result) = self.w.nested.take_by_id::<StandardPrompt>(id)
        {
            self.w.reset_asked = None;
            if result.ok().is_some_and(|a| a.choice == PromptChoice::Proceed) {
                self.reset_all();
            }
        }
        while let Some(result) = self.w.nested.take::<ColorPickerDialog>() {
            if let DialogResult::Ok(done) = result {
                self.set_color(&done.key, done.picked.color);
            }
        }
    }

    /// A slider over `range` for the number row `key`, which writes `to_value` of its result.
    fn slider(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        range: std::ops::RangeInclusive<f64>,
        step: f64,
        unit: Option<UnitKind>,
        to_value: fn(f64) -> Value,
    ) -> bool {
        let label = spec(key).map_or("", |s| tl!(s.label));
        let old = self.num_of(key).unwrap_or(*range.start());
        let mut value = old;
        let mut field = SliderField::new(label, Bind::bound(&mut value), range).step(step).layout(SliderFieldLayout::Inline);
        if let Some(unit) = unit {
            field = field.unit_kind(unit);
        }
        field.show(ui);
        let changed = value != old;
        if changed {
            let _ = self.w.put(key, &to_value(value));
        }
        changed
    }
}

impl PreferencesModel for Live<'_> {
    fn pages(&self) -> Vec<PageSpec<'_>> {
        let mut pages: Vec<PageSpec<'_>> = PREF_CATEGORIES.iter().map(|&cat| self.page(cat)).collect();
        // Language Packs after Hyphenation: a page of its own, which installs and removes at once (nothing waits for
        // OK, and there is nothing to reset).
        let packs = PageSpec::custom(crate::language_packs::PAGE, tl!(crate::language_packs::PAGE))
            .resettable(false)
            .keywords(tl!("spelling dictionary hyphenation language download install remove"));
        let at = pages.iter().position(|p| p.id == "Hyphenation").map_or(pages.len(), |i| i + 1);
        pages.insert(at, packs);
        // The agent settings, drawn whole by the framework's Agents page, on the desktop.
        #[cfg(not(target_arch = "wasm32"))]
        if self.app.agents.is_some() {
            use crate::agents::PAGE_TITLE;
            let keywords = "agents AI MCP ArtCraft Launcher control port folders";
            pages.push(PageSpec::custom(PAGE_TITLE, tl!(PAGE_TITLE)).keywords(keywords).resettable(false));
        }
        pages
    }

    fn set(&mut self, key: &str, value: PrefValue) {
        let value = match value {
            PrefValue::Choice(id) if key == "gpuPreference" => match self.w.graphics.picked(&id) {
                Some(value) => value,
                None => return,
            },
            PrefValue::Bool(b) => json!(b),
            PrefValue::Int(i) => json!(i),
            PrefValue::Float(f) => json!(f),
            PrefValue::Text(s) | PrefValue::Choice(s) => json!(s),
            // The six hex digits: preferences hold no alpha.
            PrefValue::Color(c) => json!(c.to_hex().chars().take(7).collect::<String>()),
            // A kind of value no row of this window shows.
            _ => return,
        };
        // A row the window shows is always a known key of the right kind.
        let _ = self.w.put(key, &value);
    }

    fn custom_row(&mut self, ui: &mut egui::Ui, key: &str) -> bool {
        match key {
            "uiScaling" => self.slider(ui, key, 0.75..=2.0, 0.05, Some(UnitKind::Times), |v| json!(v)),
            "anchorSize" => self.slider(ui, key, 1.0..=7.0, 1.0, None, |v| json!(v.round() as i64)),
            "editOriginal" => {
                let enabled = self.enabled(key);
                crate::original_editor::show(self.app, ui, enabled);
                false
            }
            script_access::KEY => {
                script_access::show(self.app, &mut self.w.script_access, ui);
                false
            }
            RESET_WARNINGS_KEY => {
                let turned_off: Vec<&str> = WARNING_DIALOGS.iter().copied().filter(|k| !self.bool_of(k)).collect();
                if Button::new(tl!("Reset All Warning Dialogs")).enabled(!turned_off.is_empty()).show(ui).clicked() {
                    reset_warning_dialogs(self.w, &turned_off);
                    return true;
                }
                false
            }
            "prefsFile" => {
                let (mut export, mut import, mut reset) = (false, false, false);
                let web = crate::io::is_web(self.app);
                Row::new().wrap(true).show(ui, |ui, _| {
                    export = Button::new(tl!("Export Preferences…")).show(ui).clicked();
                    // Not on the web, whose open dialog answers with the file's contents, not a path to import.
                    if !web {
                        import = Button::new(tl!("Import Preferences…")).show(ui).clicked();
                    }
                    reset = Button::new(tl!("Reset Preferences")).show(ui).clicked();
                });
                if export {
                    super::export_preferences(self.app);
                }
                if import {
                    super::import_preferences(self.app);
                }
                if reset {
                    super::ask(self.w);
                }
                false
            }
            _ => {
                // The folder rows: typed, or picked with Browse….
                let Some(sp) = spec(key) else { return false };
                let changed = PathSetting::new(tl!(sp.label), key, &mut self.w.draft, PickRequest::folder(key)).show(ui).changed;
                self.w.sync_strings();
                changed
            }
        }
    }

    fn custom_page(&mut self, ui: &mut egui::Ui, page: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if page == crate::agents::PAGE_TITLE {
            return agents_page(self, ui);
        }
        if page == crate::language_packs::PAGE {
            crate::language_packs::page(self.app, ui);
        }
        // Nothing of the draft changes: a pack installs or is removed at once.
        false
    }

    fn reset_page(&mut self, page: &str) {
        let keys: Vec<&str> = PREF_SPECS.iter().filter(|s| s.category == page).map(|s| s.key).collect();
        self.w.reset_keys(keys);
        self.reset_ui_rows(|c| c == page);
        // The Edit Original row of its page.
        if spec("editOriginalSystemDefaults").is_some_and(|s| s.category == page) {
            crate::original_editor::reset(self.app);
        }
    }

    fn nested(&mut self, ui: &mut egui::Ui) {
        self.w.nested.run(ui);
        self.take_answers();
    }

    fn nested_open(&self) -> bool {
        !self.w.nested.is_empty()
    }
}

impl PreferencesDraft for Live<'_> {
    /// A row set in the window counts even when it shows the value it opened with: a reset of a row a command changed
    /// while the window is open is still applied.
    fn differs(&self) -> bool {
        self.w.draft != self.w.opened || !self.w.touched.is_empty()
    }

    fn apply(&mut self) -> Result<(), String> {
        // A `prefs.reset` run since the last frame shows in the draft before OK reads it.
        super::apply_prefs_resets_to(self.app, Some(&mut *self.w));
        // Only the rows changed in the window: a setting changed outside it while it is open keeps its new value.
        let current = self.app.session.prefs.to_json();
        let edited: Map<String, Value> = self
            .w
            .draft
            .to::<Map<String, Value>>()
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| {
                self.w.edited(k)
                    && (k != "keyHoldDelay"
                        || self.w.explicitly_edited(k)
                        || current.get(k).and_then(Value::as_f64) == self.w.source.get::<Value>(k).as_ref().and_then(Value::as_f64))
            })
            .collect();
        let values: Map<String, Value> =
            edited.iter().filter(|(k, _)| !k.starts_with("__") && *k != AGENTS_KEY).map(|(k, v)| (k.clone(), v.clone())).collect();
        let touch_ws = values.get("touchWorkspace").and_then(Value::as_bool);
        let document_units = self.w.reset_units.as_deref().is_none_or(|u| values.get("unitsGeneral").and_then(Value::as_str) != Some(u));
        // The agent settings are saved where `vectorcraft-cli mcp` reads them, not with the preferences: only the
        // fields changed in the window, so one `prefs.agents` changed while it is open keeps its new value. First,
        // so a refused agent setting leaves the preferences unapplied too.
        if let Some(agents) = edited.get(AGENTS_KEY).and_then(Value::as_object) {
            let read = self.w.source.get::<Map<String, Value>>(AGENTS_KEY).unwrap_or_default();
            let given: Map<String, Value> = agents.iter().filter(|(k, v)| read.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
            // Agents can't widen the folders they work in. Once automation drove the window, its agent settings are
            // put back as they were read for as long as it stays open (a field may still hold injected text), and OK
            // applies nothing. An OK automation sends is refused and leaves the draft as it is.
            if !given.is_empty() && self.app.automation_is_acting() {
                return Err(tl!("Agents can't change the agent settings: the person sets them in Preferences › AI Integrations.").into());
            }
            if !given.is_empty() && self.w.automated {
                self.w.draft.set(AGENTS_KEY, &read);
                return Err(tl!(
                    "The agent settings were changed while automation used this window, so they were put back: only the person at the keyboard can change them. Close Preferences and open it again to change them."
                )
                .into());
            }
            if !given.is_empty() {
                self.app.run("prefs.agents", Value::Object(given))?;
            }
        }
        // A refused folder, typed or picked, comes back here as the engine's message.
        if !values.is_empty()
            && let Err(e) = self.app.run("prefs.set", json!({ "values": values, "documentUnits": document_units }))
        {
            // The agent settings were saved: the window shows them as saved (its own edits among them, a change made
            // outside it kept), and Apply doesn't send them again.
            if let Some(agents) = super::agent_settings(self.app) {
                self.w.draft.set(AGENTS_KEY, &agents);
                self.w.source.set(AGENTS_KEY, &agents);
                self.w.opened.set(AGENTS_KEY, &agents);
            }
            return Err(e);
        }
        let row = |key: &str| edited.get(key).and_then(Value::as_bool);
        // When OK enters the Touch workspace, the task bar is set before the switch, so it goes to the workspace being
        // left; otherwise after it, so a return from Touch gives it to the workspace returned to.
        let before_switch = touch_ws.is_some() && crate::workspaces::enters_touch(self.app, self.app.touch_screen);
        if before_switch && let Some(on) = row("__taskBar") {
            self.app.ui.task_bar = on;
        }
        if touch_ws.is_some() {
            crate::workspaces::sync_touch_workspace(self.app, self.app.touch_screen);
        }
        if let Some(on) = row("__smartGuides") {
            self.app.ui.view.smart_guides = on;
        }
        if let Some(on) = row("__snapToGrid") {
            self.app.ui.view.snap_to_grid = on;
        }
        if !before_switch && let Some(on) = row("__taskBar") {
            self.app.ui.task_bar = on;
        }
        let editor = crate::original_editor::commit(self.app);
        // The host saves the settings only when one changed.
        if !edited.is_empty() || editor {
            super::snapshot(self.app);
            self.app.prefs_changed = true;
        }
        // The row shows the task bar in use: after OK enters Touch, that is Touch's, not the value the workspace left
        // took, so a later Apply does not give the workspace left's value to Touch.
        let current = self.app.session.prefs.to_json();
        for (key, value) in current.as_object().into_iter().flatten() {
            if self.w.draft.get::<Value>(key).is_some() {
                self.w.draft.set(key, value);
            }
        }
        if let Some(state) = self.app.session.active() {
            self.w.draft.set("unitsGeneral", &state.doc.units.key());
        }
        self.w.draft.set("__smartGuides", &self.app.ui.view.smart_guides);
        self.w.draft.set("__snapToGrid", &self.app.ui.view.snap_to_grid);
        self.w.draft.set("__taskBar", &self.app.ui.task_bar);
        if let Some(agents) = super::agent_settings(self.app) {
            self.w.draft.set(AGENTS_KEY, &agents);
        }
        self.w.opened = self.w.draft.clone();
        self.w.source = self.w.draft.clone();
        self.w.touched.clear();
        self.w.reset_units = None;
        self.w.sync_strings();
        Ok(())
    }

    fn cancel(&mut self) {
        crate::original_editor::cancel(self.app);
    }
}
