//! The Preferences window's model: the pages and rows built from the engine's preference table, and what OK, Apply
//! and Cancel do with the draft.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

// PLAN: assumed import paths through the `craft_ui` facade, as in `prefs_dialog.rs`.
use craft::behavior::IconId;
use craft::host::{PickKind, PickRequest};
use craft::theme::Rgba;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::{SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamResult};
use craft::ui::patterns::preferences::{GroupSpec, PageSpec, PathSetting, PrefValue, PreferencesDraft, PreferencesModel, RowKind, RowSpec};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{GridSize, Unit};
use vectorcraft_engine::Prefs;
use vectorcraft_engine::cmd::prefscmds::{PREF_GROUPS, PrefKind, PrefSpec, spec};
use vectorcraft_engine::units::{Measure, named_type_unit};

use super::{FOLDER_ROWS, PrefsWindow, TITLE_BAR_CHOICE, UI_FIELDS, controls, descriptions, moved, placement, script_access};
use crate::VectorcraftApp;
use crate::dialogs::{form, host::HeldOk};
use crate::i18n::{Lang, LangExt as _};
use crate::workspaces::options;
use craft::color_ui::ui::ColorPickerDialog;
use craft::ui::dialog::{DialogId, DialogResult, PromptChoice, StandardPrompt};

/// Preserve an explicit selection while its font is unavailable, without labeling it Auto or
/// offering its unreadable native name. The placeholder is not another selectable language.
pub(super) fn language_choice(pref: &str, languages: Vec<Lang>) -> RowKind<'_> {
    let mut options: Vec<_> =
        std::iter::once(Entry::new("auto", tl!("Auto"))).chain(languages.iter().map(|l| Entry::new(l.code(), l.name()))).collect();
    let value = if pref.eq_ignore_ascii_case("auto") {
        "auto"
    } else {
        languages.iter().map(|l| l.code()).find(|c| c.eq_ignore_ascii_case(pref)).unwrap_or(pref)
    };
    if !options.iter().any(|entry| entry.value() == Some(&value)) {
        options.push(Entry::new(value, tl!("Language unavailable")).enabled(false));
    }
    RowKind::choice(value, options)
}

/// The preferences that give every open document their grid when `prefs.set` names them. A reset that leaves one at its
/// value is not applied, so documents keep the grid they were saved with.
const GRID_SIZE_ROWS: [&str; 2] = ["gridlineEvery", "gridSubdivisions"];

/// The pixel size every point-stored length field of this port uses.
const PIXELS_PER_INCH: f64 = 72.0;

/// The preferences that a dialog's Don't Show Again box turns off, one per dialog; General › Reset All Warning
/// Dialogs (in General › Preferences File) turns each of them back on.
pub(super) const WARNING_DIALOGS: &[&str] = &["showExternalScriptWarning"];

/// The on/off rows that a pick in the command search opens the window at instead of changing: the rows that
/// [`Live::enabled`] can dim, those that act only after the app starts again, whose notes say so, and Enable Touch
/// Workspace, which changes the whole layout.
pub(super) const OPENS_AT_ROW: &[&str] = &[
    "numbersWithoutUnitsArePoints",
    "showToolCards",
    "animatedZoom",
    "fontSamplesOnWhite",
    "warichuPreview",
    "systemTitleBar",
    "invertTextSelection",
    "lowLatencyDrawing",
    "touchWorkspace",
];

/// The row key of the Reset All Warning Dialogs button.
const RESET_WARNINGS_KEY: &str = "resetWarningDialogs";
const TRANSPARENCY_GRID_PREVIEW: &str = "transparencyGridPreview";

/// The rows whose button opens an options dialog over the window: (row key, the button's English label, other words
/// people search for it by). The dialog's OK applies its options at once, as it does when the dialog opens elsewhere.
/// Reset Section does not reset them, and Cancel in Preferences does not undo them.
pub(super) const OPTION_DIALOGS: &[(&str, &str, &str)] = &[
    ("openEyedropperOptions", "Eyedropper Options…", "sample picks up applies"),
    ("openPathfinderOptions", "Pathfinder Options…", "precision redundant points unpainted"),
    ("openPerspectiveGridOptions", "Perspective Grid Options…", "plane switching widget"),
    ("openPixelSnapOptions", "Pixel Snapping Options…", "snap snapping pixel"),
    ("openGlyphSnapOptions", "Snap to Glyph Options…", "snap snapping glyph baseline"),
];

/// A setting a tool shows in the Control bar in place of a row of the window. A search that matches it lists a button
/// that goes there.
pub(super) struct Elsewhere {
    /// The key of the button's row.
    pub(super) row: &'static str,
    /// The setting's key in the preferences.
    setting: &'static str,
    /// The page that lists it, by its id.
    page: &'static str,
    /// The tool whose options hold it (`tool.options`).
    tool: &'static str,
    /// Where it is, in English.
    pub(super) place: &'static str,
    /// What it needs while the Control bar can't show it, in English.
    pub(super) off: &'static str,
    /// What to do first while the window holds changes to apply, in English.
    pub(super) unapplied: &'static str,
}

/// The settings a search of the window finds in the Control bar.
pub(super) const ELSEWHERE: &[Elsewhere] = &[Elsewhere {
    row: "showWidthToolStartArrow",
    setting: "widthToolStartArrow",
    page: "Selection & Anchor Display",
    tool: "width",
    place: tl_later!("This switch is in the Control bar while the Width tool is active."),
    off: tl_later!(
        "This switch is in the Control bar while the Width tool is active. The bar shows it with a document in view, outside Presentation Mode."
    ),
    unapplied: tl_later!(
        "This switch is in the Control bar while the Width tool is active. Before you go there, choose Apply to keep the changes in this window or Cancel to discard them."
    ),
}];

/// A preference that is changed in a tool's options.
#[derive(Clone, Copy)]
pub(super) struct Moved {
    key: &'static str,
    /// The page a search lists it on.
    page: &'static str,
    tool: &'static str,
    /// The field of the tool's options that holds the setting.
    field: &'static str,
}

/// The preferences with a control in a tool's options that a search in the window still finds. Such a row says where
/// the setting is, and its button opens the options over the window; it shows only during a search, and Reset Section
/// leaves the setting alone.
pub(super) const MOVED: &[Moved] = &[
    Moved { key: "easeArcEnds", page: "General", tool: "arc", field: "easeEnds" },
    Moved { key: "keepEllipseAnchorsLive", page: "General", tool: "ellipse", field: "live" },
    Moved { key: "paintbrushClickDrawsDot", page: "General", tool: "paintbrush", field: "clickDrawsDot" },
];

/// The title of `tool`'s options, as their dialog writes it.
fn options_title(tool: &str) -> String {
    use crate::dialogs::{shapes, tool_options};
    if shapes::OPTION_TOOLS.contains(&tool) { shapes::options_title(tool) } else { tool_options::title(tool) }
}

/// The options dialog a row's button opened over the window.
pub(super) struct OptionsAsked {
    pub(super) id: DialogId,
    /// The preference group its OK sets, or the preference of a [`MOVED`] row.
    group: &'static str,
    /// The values it opened with: OK with the same values runs nothing.
    opening: DialogFields,
    /// What its OK runs.
    pub(super) ok: HeldOk<ParamResult>,
}

/// An options dialog of `vectorcraft-ui-dialogs`, with what its OK runs taking the app itself.
fn of_app((dialog, mut ok): (HostedParamDialog, vectorcraft_ui_dialogs::host::HeldOk<ParamResult>)) -> (HostedParamDialog, HeldOk<ParamResult>) {
    (dialog, Box::new(move |app, result| ok(app, result)))
}

/// Copies the leaves that differ from `before` into `target`. A boolean Eyedropper branch supplies the value for
/// each of its flags until a leaf is replaced.
fn overlay_group_changes(target: &mut Value, before: Option<&Value>, after: &Value) {
    if before == Some(after) {
        return;
    }
    let Value::Object(fields) = after else {
        *target = after.clone();
        return;
    };
    if target.is_null() {
        *target = Value::Object(Map::new());
    } else if target.is_boolean() {
        *target = Value::Object(fields.keys().map(|key| (key.clone(), target.clone())).collect());
    }
    if let Value::Object(target) = target {
        for (key, value) in fields {
            let old = before.and_then(|before| before.get(key));
            if old != Some(value) {
                overlay_group_changes(target.entry(key.clone()).or_insert(Value::Null), old, value);
            }
        }
    }
}

/// Compares submitted fields recursively where both values are objects.
/// For any other difference, returns the submitted value unchanged.
fn option_changes(opening: Option<&Value>, answer: &Value) -> Option<Value> {
    if opening == Some(answer) {
        return None;
    }
    let (Some(Value::Object(opening)), Value::Object(fields)) = (opening, answer) else {
        return Some(answer.clone());
    };
    let changes: Map<_, _> =
        fields.iter().filter_map(|(key, value)| option_changes(opening.get(key), value).map(|change| (key.clone(), change))).collect();
    (!changes.is_empty()).then_some(Value::Object(changes))
}

/// Removes the fields named in `changes`. An object change names fields within the stored object.
fn remove_option_changes(value: &mut Value, changes: &Value) {
    if let Value::Object(fields) = value {
        fields.retain(|key, value| match changes.get(key) {
            Some(change) if change.is_object() && value.is_object() => {
                remove_option_changes(value, change);
                true
            }
            Some(_) => false,
            None => true,
        });
    }
}

/// The draft key of the agent settings of Preferences › AI Integrations (`prefs.agents`).
pub(super) const AGENTS_KEY: &str = "integrations";

/// Preferences › AI Integrations: the agent settings ([`agent_settings`]), then Let agents use files outside their
/// folders ([`super::outside_folders`]) and the setup command for an AI app ([`super::agent_setup`]), a section apart
/// as the groups of the other pages are. Returns whether the draft changed.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page(live: &mut Live<'_>, ui: &mut egui::Ui) -> bool {
    use craft::ui::contract::{Gap, ShowContainer as _};
    use craft::ui::layout_components::Stack;
    let mut changed = false;
    Stack::new().fill_width().gap(Gap::Section).show(ui, |ui, _| {
        Stack::new().id_salt("prefs-agent-settings").fill_width().show(ui, |ui, _| changed = agent_settings(live, ui));
        Stack::new().id_salt("prefs-agent-outside-folders").fill_width().show(ui, |ui, _| super::outside_folders::show(live.app, live.w, ui));
        super::agent_setup::show(live.app, live.w, ui);
    });
    changed
}

/// The framework's Agents page over the agent settings in the draft. With the suite's `AI-MCP` flag the ArtCraft
/// Launcher's switch decides and the page shows the link, the folders and the closed-app choice. Without it, Let AI
/// agents use this window ([`crate::agents::CONNECT_AGENTS`], VectorCraft's own consent) comes first, under a line that
/// says what it does, then the page's Allow Agent Control (a veto either way) and Control Port. A pass driven by the
/// agent link or the control channel (a simulated click or key) changes none of them: an agent can't grant itself
/// access. Returns whether the draft changed.
#[cfg(not(target_arch = "wasm32"))]
fn agent_settings(live: &mut Live<'_>, ui: &mut egui::Ui) -> bool {
    use craft::ui::choice::Checkbox;
    use craft::ui::contract::{Bind, Props as _, Show as _};
    use craft::ui::display::{Shade, Text};
    let Some((status, mcp_flag)) = crate::agents::page_state(live.app) else { return false };
    let before = live.w.draft.get::<Value>(AGENTS_KEY);
    let mut changed = false;
    if !mcp_flag {
        Text::new(if live.app.files_outside_folders() {
            tl!(
                "While Let AI agents use this window and Allow Agent Control are on, AI apps on this computer can use this window through vectorcraft-cli mcp."
            )
        } else {
            tl!(
                "While Let AI agents use this window and Allow Agent Control are on, AI apps on this computer can use this window through vectorcraft-cli mcp. Agents open and save files only in their agent folders, by default Documents/ArtCraft/Agents/VectorCraft."
            )
        })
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
pub(super) fn intern(text: String) -> &'static str {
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
        "s" => Some(UnitKind::Seconds),
        _ => None,
    }
}

/// Preferences nothing reads yet. The window does not show them and its Reset Section leaves them alone; they stay
/// stored, and prefs.set, prefs.get, prefs.import and Reset All Preferences still take them.
const UNREAD: [&str; 4] = ["scratchPrimary", "scratchSecondary", "copyAicb", "aicbMode"];

/// The note under a setting the desktop app reads once, when it starts.
pub(super) fn applies_at_start() -> String {
    tl!("Applies the next time VectorCraft starts.").to_string()
}

/// The search text of the row `key` labeled `english`: the label, the key, its section's title in the interface's
/// language and in English, and other words people search for it by.
pub(super) fn keywords(key: &str, english: &str) -> &'static str {
    keywords_in(crate::i18n::current(), key, english)
}

/// [`keywords`] with the section's title in `lang`.
pub(super) fn keywords_in(lang: Lang, key: &str, english: &str) -> &'static str {
    let (title, english_title) = match placement::place(key) {
        Some((_, section)) if !section.title.is_empty() => (crate::i18n::tr(lang, section.title), section.title),
        _ => ("", ""),
    };
    let words = [english, key, title, english_title, placement::synonyms(key)];
    let set = set_labels(key).flat_map(|label| [label, crate::i18n::tr(lang, label)]);
    intern(words.into_iter().chain(set).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))
}

/// Whether the window shows the row `key` on this platform and with `app`'s host services.
pub(super) fn shown_here(app: &VectorcraftApp, key: &str) -> bool {
    on_this_platform(key)
        && match key {
            // Only where the session keeps script grants: not without a settings folder, and not on the web.
            script_access::KEY => app.session.script_data_dir().is_some(),
            "editOriginal" => app.services.check_application.is_some() && app.services.open_in_application.is_some(),
            // Only where a hosting page can hand files over (the web).
            "hostSaveInPlace" => app.services.page_inbox.is_some(),
            // Title Bar sets both.
            "systemTitleBar" | "appTitleBar" => !TITLE_BAR_CHOICE,
            _ => true,
        }
}

/// Whether the preference or window row `key` has an effect in the app on this platform.
pub(super) fn on_this_platform(key: &str) -> bool {
    match key {
        key if UNREAD.contains(&key) => false,
        // macOS always has the system's title bar, the web has none.
        "systemTitleBar" => cfg!(all(not(target_arch = "wasm32"), not(target_os = "macos"))),
        controls::TITLE_BAR_KEY | "appTitleBar" => TITLE_BAR_CHOICE,
        "linuxDisplayServer" => cfg!(target_os = "linux"),
        "explorerAppIcon" => cfg!(windows),
        // The macOS menu bar is the system's, and Alt (Option) does not reach it.
        "altSelectsMenuBar" => !cfg!(target_os = "macos"),
        "monitorProfileDisplay" | "lowLatencyDrawing" => !cfg!(target_arch = "wasm32"),
        // On the web a document has no folder next to it.
        "loadDocumentFonts" => !cfg!(target_arch = "wasm32"),
        // The web build reads no .zip archives.
        "pluginZipArchives" => !cfg!(target_arch = "wasm32"),
        // The web saves by downloading: it makes no automatic saves.
        "saveToFileAutomatically" | "saveToFileInterval" => !cfg!(target_arch = "wasm32"),
        // Without the condensed tab-title face (web builds, builds without craft-fonts) tab titles already draw in
        // the label's semibold face.
        "regularWidthTabTitles" => vectorcraft_text::craft_fonts::has_tab_title_face(),
        _ => true,
    }
}

/// The names of the row `key` as the window shows it in `app`, each in English and in `lang`: the row's label, or the
/// labels of its buttons. Empty for a row the window hides here and for a key that names no row.
pub(super) fn row_names(app: &VectorcraftApp, lang: Lang, key: &'static str) -> Vec<(&'static str, &'static str)> {
    if !shown_here(app, key) {
        return Vec::new();
    }
    let english: &[&'static str] = match key {
        placement::PREFS_FILE_KEY if crate::io::is_web(app) => &["Export Preferences…", "Reset All Preferences…"],
        placement::PREFS_FILE_KEY => &["Export Preferences…", "Import Preferences…", "Reset All Preferences…"],
        RESET_WARNINGS_KEY => &["Reset All Warning Dialogs"],
        script_access::KEY => &["Script File Access"],
        "editOriginal" => &["Edit Original with:"],
        controls::AUTO_THREADS_KEY => &[controls::AUTO_THREADS_LABEL],
        _ => {
            let Some(label) = label_of(key) else { return Vec::new() };
            // A label that names a modifier key names the platform's.
            let shown = controls::modifier_name(key, crate::keymap::platform().is_mac()).unwrap_or(label);
            return vec![(shown, crate::i18n::tr(lang, shown))];
        }
    };
    english.iter().map(|label| (*label, crate::i18n::tr(lang, label))).collect()
}

/// The English labels of the preferences that the window row `key` sets in place of rows of their own.
fn set_labels(key: &str) -> impl Iterator<Item = &'static str> {
    let set: &[&str] = if key == controls::TITLE_BAR_KEY { &["systemTitleBar", "appTitleBar"] } else { &[] };
    set.iter().filter_map(|key| spec(key)).map(|sp| sp.label)
}

/// The English names that find the row `key`: its label ([`label_of`]), then those of the preferences it sets.
pub(super) fn labels_of(key: &str) -> impl Iterator<Item = &'static str> {
    label_of(key).into_iter().chain(set_labels(key))
}

/// The English label of the row `key` that is a preference, a UI-only field, an options dialog's button or Title Bar.
fn label_of(key: &str) -> Option<&'static str> {
    if key == controls::TITLE_BAR_KEY {
        return Some(controls::TITLE_BAR_LABEL);
    }
    spec(key)
        .map(|sp| sp.label)
        .or_else(|| UI_FIELDS.iter().find(|field| field.0 == key).map(|field| field.2))
        .or_else(|| OPTION_DIALOGS.iter().find(|dialog| dialog.0 == key).map(|dialog| dialog.1))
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

    /// Whether Render Threads is automatic (-1, or any value under 0 a settings file holds). A whole number written
    /// as `8.0` is a count, as the engine reads it.
    fn threads_automatic(&self) -> bool {
        self.num_of("renderThreads").is_none_or(|n| n < 0.0)
    }

    /// Title Bar as the draft's `systemTitleBar` and `appTitleBar` set it.
    fn title_bar_choice(&self) -> RowKind<'static> {
        let value = controls::title_bar(self.bool_of("systemTitleBar"), self.bool_of("appTitleBar"));
        RowKind::choice(value, controls::TITLE_BARS.iter().map(|o| Entry::new(o.0, tl!(o.1))).collect())
    }

    /// Sets both preferences under Title Bar to what the choice `id` means.
    fn set_title_bar(&mut self, id: &str) {
        let Some((system, app)) = controls::title_bar_prefs(id) else { return };
        let _ = self.w.put("systemTitleBar", &json!(system));
        let _ = self.w.put("appTitleBar", &json!(app));
    }

    /// Whether the panels are drawn dark at the window's Brightness.
    fn dark(&self) -> bool {
        use crate::theme::Brightness;
        matches!(Brightness::parse(self.text_of("uiBrightness")).unwrap_or_default(), Brightness::Dark | Brightness::MediumDark)
    }

    /// Can the draft or a workspace override supply picas to a length field?
    fn picas_in_use(&self) -> bool {
        let overrides = self.app.session.unit_overrides;
        [overrides.general, overrides.stroke, overrides.type_size].contains(&Some(Unit::Picas))
            || ["unitsGeneral", "unitsStroke", "unitsType", "unitsAsianType"].iter().any(|k| self.text_of(k) == Unit::Picas.key())
    }

    /// Whether the row `key` acts now: a setting that works only while another allows it is dimmed otherwise. An on/off
    /// row with a condition here is also in [`OPENS_AT_ROW`].
    fn enabled(&self, key: &str) -> bool {
        match key {
            // Only tells points from picas: dimmed unless a unit is Picas.
            "numbersWithoutUnitsArePoints" => self.picas_in_use(),
            // Replaces the tool tips: dimmed while Show Tool Tips is off.
            "showToolCards" => self.bool_of("showToolTips"),
            "animatedZoom" => self.bool_of("gpuPerformance"),
            // Draws the samples that Enable in-menu font previews shows.
            "fontSamplesOnWhite" => self.bool_of("fontPreview"),
            // Warichu Settings is in the Character panel menu only with the East Asian options.
            "warichuPreview" => self.bool_of("showEastAsianOptions"),
            "keyHoldDelay" => self.bool_of("holdShortcuts"),
            // Automatic Render Threads holds -1 while it is on. The web version always draws without worker threads.
            "renderThreads" => !cfg!(target_arch = "wasm32") && !self.threads_automatic(),
            controls::AUTO_THREADS_KEY => !cfg!(target_arch = "wasm32"),
            // The environment variable chooses the frame while it is set.
            controls::TITLE_BAR_KEY | "systemTitleBar" => self.app.titlebar_from_env.is_none(),
            // The Classic colour scheme has its own accent.
            "uiAccent" => crate::theme::Scheme::parse(self.text_of("uiColorScheme")).unwrap_or_default() == crate::theme::Scheme::Modern,
            "editOriginal" => !self.bool_of("editOriginalSystemDefaults"),
            // The interval of Save Changes to File Automatically.
            "saveToFileInterval" => self.bool_of("saveToFileAutomatically"),
            // A window without inversion support still lets users turn it off.
            "invertTextSelection" => self.app.services.invert_triangles.is_some() || self.bool_of("invertTextSelection"),
            _ => true,
        }
    }

    /// Whether the window shows the row `key`.
    fn visible(&self, key: &str) -> bool {
        match key {
            script_access::KEY => self.w.script_access.is_some(),
            _ => shown_here(self.app, key),
        }
    }

    /// The notes drawn under the row `key`, in order.
    fn notes(&self, key: &str) -> Vec<String> {
        if matches!(key, controls::TITLE_BAR_KEY | "systemTitleBar")
            && let Some(variable) = self.app.titlebar_from_env
        {
            // The sentence with the name of the variable that is set, in every translation.
            let note = tl!("The VECTORCRAFT_TITLEBAR environment variable chooses the title bar while it is set.");
            return vec![note.replace("VECTORCRAFT_TITLEBAR", variable)];
        }
        match key {
            controls::TITLE_BAR_KEY => {
                let automatic = if self.app.desktop_keeps_frame {
                    tl!("On this desktop, Automatic uses the desktop's title bar.")
                } else {
                    tl!("On this desktop, Automatic uses VectorCraft's title bar.")
                };
                vec![automatic.to_string(), applies_at_start()]
            }
            // The window's decorations are chosen once, when the app starts.
            "systemTitleBar" => vec![applies_at_start()],
            "gpuPreference" | "lowLatencyDrawing" => vec![applies_at_start()],
            "linuxDisplayServer" => vec![
                applies_at_start(),
                // Many Wayland desktops give a drawing tablet's pen to the window only through XWayland (#2028).
                tl!("If a drawing tablet's pen doesn't draw, choose an X11 (XWayland) option.").to_string(),
            ],
            "monitorProfileDisplay" => vec![self.app.display_profile.note(self.bool_of(key))],
            "invertTextSelection" if self.app.services.invert_triangles.is_none() => {
                vec![tl!("This window cannot invert the colors under selected text.").to_string()]
            }
            "hyphenationExceptions" => vec![tl!("Separate the words with commas.").to_string()],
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
        let row = RowSpec::new(key, label, kind).keywords(keywords(key, english)).visible(self.visible(key)).enabled(self.enabled(key));
        match self.help(key) {
            Some(help) => row.help(help),
            None => row,
        }
    }

    /// The row of the preference `sp`.
    fn spec_row(&self, sp: &'static PrefSpec) -> RowSpec<'_> {
        let key = sp.key;
        // A label that names a modifier key names the platform's.
        let label = controls::modifier_label(key, crate::keymap::platform().is_mac()).unwrap_or_else(|| tl!(sp.label));
        let custom = |label: &'static str| self.row(key, label, sp.label, RowKind::Custom);
        let (decimals, step) = controls::number(key);
        let mut segments = false;
        let kind = match sp.kind {
            PrefKind::Bool => RowKind::Bool(self.bool_of(key)),
            PrefKind::Num { .. } | PrefKind::Int { .. } if matches!(key, "uiScaling" | "anchorSize") => return custom(label),
            PrefKind::Num { min, max, unit } => {
                let field = RowKind::float(self.num_of(key).unwrap_or(min), min..=max, decimals);
                match counted(unit) {
                    Some(kind) => field.counting(kind),
                    None if !unit.is_empty() => field.unit_text(tl!(unit)),
                    None => field,
                }
            }
            // Under Automatic Render Threads: dimmed while it is on, showing the count it gives.
            PrefKind::Int { max, .. } if key == "renderThreads" => {
                let (threads, max) = match self.num_of(key) {
                    Some(n) if n >= 0.0 => (n.round() as i64, max),
                    // `VECTORCRAFT_RENDER_THREADS` can make the automatic count larger than a count the field takes.
                    _ => (self.w.automatic_threads, max.max(self.w.automatic_threads)),
                };
                RowKind::int(threads, 0..=max)
            }
            PrefKind::Length { min, max, measure } => {
                // In the window's own Units choice, so a change there shows right away.
                let name = self.text_of(measure.pref_key());
                let unit = if measure == Measure::Type { named_type_unit(name) } else { Unit::named(name) };
                let shown = crate::canvas::rulers::unit_kind(unit.unwrap_or_default());
                let lengths = LengthUnits::new(UnitKind::Points, shown, PIXELS_PER_INCH);
                let lengths = crate::fields::bare_points(lengths, self.bool_of("numbersWithoutUnitsArePoints"));
                RowKind::length(self.num_of(key).unwrap_or(min), min..=max, lengths)
            }
            PrefKind::Int { min, max } => {
                let field = RowKind::int(self.w.draft.get::<i64>(key).unwrap_or(min), min..=max);
                match controls::int_unit(key) {
                    Some(unit) => field.counting(unit),
                    None => field,
                }
            }
            PrefKind::Choice(opts) => {
                let value = opts.iter().find(|o| o.0 == self.text_of(key)).map_or("", |o| o.0);
                segments = controls::segmented(key, opts.iter().map(|o| tl!(o.1)));
                let choice = RowKind::choice(value, opts.iter().map(|o| Entry::new(o.0, tl!(o.1))).collect());
                // Each accent's swatch beside its name.
                if key == "uiAccent" { choice.colors(controls::accent_colors(self.dark())) } else { choice }
            }
            PrefKind::Color => {
                let hex = self.w.draft.get::<String>(key).unwrap_or_default();
                RowKind::Color(Rgba::from_hex(&hex).unwrap_or(Rgba::BLACK))
            }
            PrefKind::Text if key == "interfaceLanguage" => language_choice(self.text_of(key), Lang::for_picker()),
            // The folder rows: typed, or picked where the host has a folder picker (not on the web).
            PrefKind::Text if FOLDER_ROWS.contains(&key) && crate::file_asks::can(self.app, PickKind::Folder) => {
                let mut row = custom("");
                if label != sp.label {
                    row.keywords = intern(format!("{} {label}", row.keywords));
                }
                return row;
            }
            PrefKind::Text if FOLDER_ROWS.contains(&key) => {
                return self.row(key, label, sp.label, RowKind::Text(self.text_of(key))).placeholder(self.folder_hint(key));
            }
            PrefKind::Text => RowKind::Text(self.text_of(key)),
        };
        let row = self.row(key, label, sp.label, kind);
        let row = if segments { row.pills(true) } else { row };
        match step {
            Some(step) => row.step(step),
            None => row,
        }
    }

    /// What the empty field of the folder row `key` shows: the folder used while the setting is empty.
    fn folder_hint(&self, key: &str) -> &'static str {
        match key {
            // The web keeps copies in the browser's storage; a desktop app without a default folder keeps none.
            "recoveryFolder" if crate::io::is_web(self.app) => tl!("Browser storage"),
            "recoveryFolder" => self.app.session.recovery.default_folder().map_or(tl!("None"), |f| intern(f.to_string())),
            // No default where there is no home folder (the web).
            "templatesFolder" => self.w.templates_default.as_deref().map_or(tl!("None"), |f| intern(f.to_string())),
            _ => tl!("None"),
        }
    }

    /// The row `key` as [`placement`] places it: a UI-only row, a preference, or one of the window's own rows.
    fn placed_row(&self, key: &'static str) -> Option<RowSpec<'_>> {
        if let Some(&(key, _, label)) = UI_FIELDS.iter().find(|f| f.0 == key) {
            return Some(self.row(key, tl!(label), label, RowKind::Bool(self.bool_of(key))));
        }
        if let Some(sp) = spec(key) {
            return Some(self.spec_row(sp));
        }
        if let Some(&(key, button, words)) = OPTION_DIALOGS.iter().find(|d| d.0 == key) {
            // The button's label in the interface's language and in English.
            return Some(self.row(key, "", intern(format!("{} {button} {words}", tl!(button))), RowKind::Custom));
        }
        let (label, english, kind) = match key {
            placement::PREFS_FILE_KEY => ("", "export import reset preferences reset all preferences", RowKind::Custom),
            RESET_WARNINGS_KEY => ("", "Reset All Warning Dialogs don't show again", RowKind::Custom),
            script_access::KEY => (tl!("Script File Access"), "Script File Access revoke read write file folder", RowKind::CustomRows),
            "editOriginal" => ("", "Edit Original with PhotoCraft", RowKind::Custom),
            TRANSPARENCY_GRID_PREVIEW => ("", "Transparency Grid Preview", RowKind::Custom),
            controls::AUTO_THREADS_KEY => (tl!("Automatic Render Threads"), controls::AUTO_THREADS_LABEL, RowKind::Bool(self.threads_automatic())),
            controls::TITLE_BAR_KEY => (tl!("Title Bar"), controls::TITLE_BAR_LABEL, self.title_bar_choice()),
            _ => return None,
        };
        Some(self.row(key, label, english, kind))
    }

    /// The row a search finds for a setting that is elsewhere, in a group without a title: the setting's name and the
    /// button that goes to it.
    fn elsewhere_group(&self, elsewhere: &Elsewhere) -> Option<GroupSpec<'_>> {
        let setting = spec(elsewhere.setting)?;
        let row = self.row(elsewhere.row, tl!(setting.label), intern(format!("{} {}", setting.label, setting.key)), RowKind::Custom);
        Some(GroupSpec::new(None, vec![row.help(tl!(self.elsewhere_blocked(elsewhere).unwrap_or(elsewhere.place)))]))
    }

    /// Why the button that goes to the setting is disabled, in English: the Control bar can't show the setting, or the
    /// window, which closes on the way there, holds changes to apply.
    fn elsewhere_blocked(&self, elsewhere: &Elsewhere) -> Option<&'static str> {
        if crate::toolbar::width_options_off(self.app).is_some() { Some(elsewhere.off) } else { self.differs().then_some(elsewhere.unapplied) }
    }

    /// Goes to the setting: its tool's options show, and the window closes.
    fn go_elsewhere(&mut self, elsewhere: &Elsewhere) {
        match self.app.run("tool.options", json!({ "tool": elsewhere.tool })) {
            Ok(_) => self.w.leave = true,
            Err(e) => self.app.status(e),
        }
    }

    /// The page `placed`: its sections, each a group of its rows, then the settings a search finds in the Control bar
    /// ([`ELSEWHERE`]) and, during a search, the preferences of its category whose control is elsewhere ([`moved`]).
    fn page(&self, placed: &'static placement::Page) -> PageSpec<'_> {
        let mut groups: Vec<_> = placed
            .sections
            .iter()
            .map(|section| {
                let title = (!section.title.is_empty()).then(|| tl!(section.title));
                let mut rows: Vec<_> = section.keys.iter().filter_map(|&key| self.placed_row(key)).collect();
                let mut threads = rows.iter_mut().filter(|row| matches!(row.key, controls::AUTO_THREADS_KEY | "renderThreads"));
                if let (Some(automatic), Some(manual)) = (threads.next(), threads.next()) {
                    let keywords = intern(
                        [automatic.label, automatic.keywords, automatic.help.unwrap_or(""), manual.label, manual.keywords, manual.help.unwrap_or("")]
                            .join("\n"),
                    );
                    automatic.keywords = keywords;
                    manual.keywords = keywords;
                }
                GroupSpec::new(title, rows)
            })
            .chain(ELSEWHERE.iter().filter(|e| self.w.searched && e.page == placed.id).filter_map(|e| self.elsewhere_group(e)))
            .collect();
        if self.w.searching {
            groups.extend(moved::group(self, placed.id));
        }
        // The id is the English category (the window's `selected`, `prefs_dialog::page`).
        let mut page = PageSpec::new(placed.id, tl!(placed.id), Vec::new());
        page.groups = groups;
        if self.w.searching {
            let rows: Vec<_> = MOVED.iter().filter(|moved| moved.page == placed.id).filter_map(|moved| self.moved_row(moved)).collect();
            if !rows.is_empty() {
                page.groups.push(GroupSpec::new(Some(tl!("In the Tools' Own Options")), rows));
            }
        }
        page
    }

    /// The row a search shows for a preference of [`MOVED`]: its name, where it is changed and a button that leads there.
    fn moved_row(&self, &Moved { key, tool, .. }: &Moved) -> Option<RowSpec<'_>> {
        let sp = spec(key)?;
        let help = crate::i18n::fmt(tl!("Change this setting in {dialog}."), &[("dialog", &options_title(tool))]);
        // The dialog says what the setting does; a search finds the row by those words too.
        let does = match key {
            "easeArcEnds" => crate::dialogs::shapes::ease_ends_help(),
            "keepEllipseAnchorsLive" => crate::dialogs::shapes::live_help(),
            "paintbrushClickDrawsDot" => crate::dialogs::freehand::click_dot_help(),
            _ => "",
        };
        let mut row = self.row(key, tl!(sp.label), sp.label, RowKind::Custom).help(intern(help));
        row.keywords = intern(format!("{} {does}", row.keywords));
        Some(row)
    }

    /// The button of a [`MOVED`] row, with the tool's icon.
    fn moved_button(&mut self, ui: &mut egui::Ui, &Moved { key, tool, .. }: &Moved) {
        let icons = crate::icons::ToolIcons::of(&self.app.session.prefs);
        let icon = vectorcraft_tools::tool_info(tool).map_or("square-dashed", |t| icons.tool_icon(t.icon));
        if Button::new(format!("{}…", options_title(tool))).icon(IconId::new(icon)).show(ui).clicked() {
            self.open_options(key);
        }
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

    /// Sets the UI-only rows whose keys `reset` names to their defaults.
    fn reset_ui_rows(&mut self, reset: impl Fn(&str) -> bool) {
        for (key, value) in super::default_ui_fields(&self.app.ui) {
            if reset(key) {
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
        #[cfg(not(target_arch = "wasm32"))]
        super::outside_folders::take_answer(self.app, self.w);
        let _ = self.take_options_answer();
    }

    /// Opens the options dialog for `key` over Preferences and records its preference group and opening fields.
    pub(super) fn open_options(&mut self, key: &str) {
        if self.w.options_asked.as_ref().is_some_and(|asked| self.w.nested.stack().contains(asked.id)) {
            return;
        }
        let Some(ctx) = self.app.ui_ctx.clone() else { return };
        use crate::dialogs::{eyedropper, freehand, glyph_snap_options, pathfinder_options, perspective_options, pixel_snap_options, shapes};
        let (group, opened) = match key {
            "easeArcEnds" => ("easeArcEnds", Some(shapes::options_dialog(self.app, &ctx, "arc"))),
            "keepEllipseAnchorsLive" => ("keepEllipseAnchorsLive", Some(shapes::options_dialog(self.app, &ctx, "ellipse"))),
            "paintbrushClickDrawsDot" => ("paintbrushClickDrawsDot", Some(freehand::dialog(self.app, &ctx, "paintbrush"))),
            "openEyedropperOptions" => ("eyedropper", Some(of_app(eyedropper::dialog(self.app, &ctx)))),
            "openPathfinderOptions" => ("pathfinder", Some(of_app(pathfinder_options::dialog(self.app, &ctx)))),
            "openPerspectiveGridOptions" => ("perspectiveWidget", perspective_options::dialog(self.app, &ctx).map(of_app)),
            "openPixelSnapOptions" => ("pixelSnap", Some(of_app(pixel_snap_options::dialog(self.app, &ctx)))),
            "openGlyphSnapOptions" => ("glyphSnap", Some(of_app(glyph_snap_options::dialog(self.app, &ctx)))),
            _ => return,
        };
        if let Some((dialog, ok)) = opened {
            let opening = dialog.fields().clone();
            let id = self.w.nested.open(dialog.instance("preferences").held_ok());
            self.w.options_asked = Some(OptionsAsked { id, group, opening, ok });
        }
    }

    /// Sends changed fields to the options command and copies the accepted values into the Preferences draft. The options
    /// of a [`MOVED`] row are sent whole: their OK sets what changed.
    /// A command error keeps the dialog open with the reason in the interface language. Returns the result, with an error
    /// in English, or `None` if there is no OK to process.
    pub(super) fn take_options_answer(&mut self) -> Option<Result<(), String>> {
        let mut asked = self.w.options_asked.take()?;
        let id = asked.id;
        let verdict = self.w.nested.get_mut_by_id::<HostedParamDialog>(id).and_then(HostedParamDialog::take_ok).map(|mut answer| {
            let opening = Value::Object(form::json_of(&[], &asked.opening));
            let accepted = Value::Object(form::json_of(&[], &answer.fields));
            let changes = option_changes(Some(&opening), &accepted);
            let verdict = if let Some(moved) = MOVED.iter().find(|moved| moved.key == asked.group) {
                // The dialog holds a tool's options beside the preference, and its OK takes all the fields.
                let switched = crate::dialogs::tool_options::switch_changed(&answer.fields, moved.field);
                (asked.ok)(self.app, &answer).map(|()| {
                    // Also when a command set the same value meanwhile: OK then replaces a staged reset of the setting.
                    if switched {
                        let now = self.app.session.prefs.to_json()[asked.group].clone();
                        self.w.read(asked.group, &now);
                        self.w.opened.set(asked.group, &now);
                    }
                })
            } else if let Some(Value::Object(changes)) = changes {
                answer.fields = form::fields_of(&[], &changes);
                (asked.ok)(self.app, &answer).map(|()| self.merge_options(asked.group, &Value::Object(changes)))
            } else {
                Ok(())
            };
            if let Some(dialog) = self.w.nested.get_mut_by_id::<HostedParamDialog>(id) {
                dialog.answer_ok(verdict.clone().map_err(|why| crate::i18n::reason(&why).into()));
            }
            verdict
        });
        if self.w.nested.take_by_id::<HostedParamDialog>(id).is_none() {
            self.w.options_asked = Some(asked);
        }
        verdict
    }

    /// Copies the stored values of edited fields and whole-branch assignments into the draft and its baselines.
    /// Other staged fields, including defaults staged by Reset All Preferences, remain staged.
    fn merge_options(&mut self, key: &str, changes: &Value) {
        let prefs = self.app.session.prefs.to_json();
        let (Some(current), Some(mut draft)) = (prefs.get(key), self.w.draft.get::<Value>(key)) else { return };
        let mut unchanged = current.clone();
        remove_option_changes(&mut unchanged, changes);

        // A touched group stages every supplied leaf. An empty baseline keeps the other leaves staged.
        let mut source = if self.w.touched.remove(key) { Value::Null } else { self.w.source.get::<Value>(key).unwrap_or_default() };
        overlay_group_changes(&mut draft, Some(&unchanged), current);
        overlay_group_changes(&mut source, Some(&unchanged), current);
        self.w.draft.set(key, &draft);
        self.w.source.set(key, &source);
        self.w.opened.set(key, &source);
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
        let mut pages: Vec<PageSpec<'_>> = placement::PREF_PLACEMENT.iter().map(|placed| self.page(placed)).collect();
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
            let keywords = "agents AI MCP ArtCraft Launcher control port folders setup command JSON Claude Code vectorcraft-cli";
            pages.push(PageSpec::custom(PAGE_TITLE, tl!(PAGE_TITLE)).keywords(keywords).resettable(false));
        }
        pages
    }

    fn set(&mut self, key: &str, value: PrefValue) {
        // Automatic Render Threads sets Render Threads: -1 when turned on, and the count it gives when turned off.
        if key == controls::AUTO_THREADS_KEY {
            if let PrefValue::Bool(on) = value
                && on != self.threads_automatic()
            {
                if !on {
                    self.w.automatic_threads = controls::automatic_threads();
                    let threads = self.w.automatic_threads.min(controls::MAX_THREADS);
                    let before = (!self.w.edited("renderThreads")).then(|| self.w.draft.get::<i64>("renderThreads")).flatten();
                    let _ = self.w.put("renderThreads", &json!(threads));
                    // Kept after the write, which clears it.
                    self.w.render_threads_before_toggle = before;
                } else if self.w.render_threads_before_toggle == Some(controls::AUTO_THREADS)
                    && let Some(value) = self.w.source.get::<Value>("renderThreads")
                {
                    // Back at the value the window read before the toggle, the row shows the value it last read, which
                    // a command may have changed since, and is unedited.
                    self.w.read("renderThreads", &value);
                    self.w.opened.set("renderThreads", &value);
                } else {
                    let _ = self.w.put("renderThreads", &json!(controls::AUTO_THREADS));
                }
            }
            return;
        }
        if key == controls::TITLE_BAR_KEY {
            if let PrefValue::Choice(id) = value {
                self.set_title_bar(&id);
            }
            return;
        }
        // The field is dimmed while Automatic Render Threads is on: a count it commits in the pass that turned the box
        // on comes after the box's edit, and leaves the box on.
        if key == "renderThreads" && self.threads_automatic() {
            return;
        }
        let value = match value {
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
        if let Some(&(_, button, _)) = OPTION_DIALOGS.iter().find(|d| d.0 == key) {
            if Button::new(tl!(button)).show(ui).clicked() {
                self.open_options(key);
            }
            // Nothing of the draft changes: the dialog applies its own options.
            return false;
        }
        if let Some(moved) = moved::of(key) {
            if moved::button(ui, moved) {
                self.w.leave_for = Some(moved);
            }
            return false;
        }
        if let Some(elsewhere) = ELSEWHERE.iter().find(|e| e.row == key) {
            let on = self.elsewhere_blocked(elsewhere).is_none();
            if Button::new(tl!("Show in the Control Bar")).enabled(on).show(ui).clicked() {
                self.go_elsewhere(elsewhere);
            }
            return false;
        }
        if let Some(moved) = MOVED.iter().find(|moved| moved.key == key) {
            self.moved_button(ui, moved);
            return false;
        }
        match key {
            "uiScaling" => self.slider(ui, key, 0.75..=2.0, 0.05, Some(UnitKind::Times), |v| json!(v)),
            "anchorSize" => self.slider(ui, key, 1.0..=7.0, 1.0, None, |v| json!(v.round() as i64)),
            TRANSPARENCY_GRID_PREVIEW => {
                let size = GridSize::parse(self.text_of("transparencyGridSize")).unwrap_or_default();
                let first = self.w.draft.get::<String>("transparencyGridColor1").unwrap_or_default();
                let second = self.w.draft.get::<String>("transparencyGridColor2").unwrap_or_default();
                let colors = Prefs::transparency_grid_colors([&first, &second]);
                let display = self.app.display_profile.transform(self.app.session.prefs.monitor_profile_display);
                let colors = colors.map(|c| crate::display_profile::color32(display.as_deref(), crate::panels::c32(&c)));
                crate::canvas::transparency_grid_preview(tl!("Transparency Grid Preview"), size, colors).show(ui);
                false
            }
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
            placement::PREFS_FILE_KEY => {
                let (mut export, mut import, mut reset) = (false, false, false);
                let web = crate::io::is_web(self.app);
                Row::new().wrap(true).show(ui, |ui, _| {
                    export = Button::new(tl!("Export Preferences…")).show(ui).clicked();
                    // Not on the web, whose open dialog answers with the file's contents, not a path to import.
                    if !web {
                        import = Button::new(tl!("Import Preferences…")).show(ui).clicked();
                    }
                    reset = Button::new(tl!("Reset All Preferences…")).show(ui).clicked();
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
                let hint = self.folder_hint(key);
                let output = PathSetting::new(tl!(sp.label), key, &mut self.w.draft, PickRequest::folder(key)).placeholder(hint).show(ui);
                let touched = output.changed || output.picked.is_some();
                if touched {
                    self.w.note_folder_edit(key, output.picked.is_some());
                    // OK saves the folder set in the window, even if Browse picks the folder the field already shows.
                    self.w.touched.insert(key.to_string());
                }
                self.w.sync_strings();
                touched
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

    /// Reset Section: the rows the page shows (its [`placement`]) take their defaults, the ones this platform hides
    /// included. A preference shown on another page than its category's is reset there.
    fn reset_page(&mut self, page: &str) {
        let Some(placed) = placement::page(page) else { return };
        self.w.reset_keys(placed.keys().filter(|key| !UNREAD.contains(key)));
        self.reset_ui_rows(|key| placed.keys().any(|k| k == key));
        // The Edit Original row of its page.
        if placed.keys().any(|k| k == "editOriginal") {
            crate::original_editor::reset(self.app);
        }
    }

    fn nested(&mut self, ui: &mut egui::Ui) {
        // Called each pass from the window's body, so `ui` is in the window's viewport.
        self.w.viewport = Some(ui.ctx().viewport_id());
        crate::dialogs::tool_options::sync(self.app);
        // A run that only measures the window can't announce the change.
        if !craft::ui::runtime::measure::active(ui.ctx())
            && let Some(asked) = self.w.options_asked.as_ref().filter(|asked| asked.group == "easeArcEnds")
            && let Some(dialog) = self.w.nested.get_by_id::<HostedParamDialog>(asked.id)
        {
            crate::dialogs::shapes::sync_arc_picture(ui.ctx(), self.app, dialog.fields());
        }
        self.w.nested.run(ui);
        if let Some(asked) = &self.w.options_asked
            && MOVED.iter().any(|moved| moved.key == asked.group)
            && let Some(dialog) = self.w.nested.get_mut_by_id::<HostedParamDialog>(asked.id)
        {
            crate::dialogs::tool_options::announce_move(ui.ctx(), asked.group, dialog);
        }
        self.take_answers();
    }

    fn nested_open(&self) -> bool {
        !self.w.nested.is_empty()
    }
}

impl Live<'_> {
    /// Saves the edited rows with one `prefs.set`. A folder that automation gave has to lie inside the window's
    /// automation roots; one that the person gave does not.
    fn save_values(&mut self, values: Map<String, Value>, document_units: bool) -> Result<Value, String> {
        use vectorcraft_engine::{cmd::prefscmds::with_folder_roots, file_access};
        let folders = FOLDER_ROWS.into_iter().filter_map(|key| {
            let path = values.get(key)?.as_str()?;
            let given = self.w.given_folders.get(key).is_some_and(|paths| paths.contains(path));
            (!path.is_empty()).then_some((key, given))
        });
        let (given, personal): (Vec<_>, Vec<_>) = folders.partition(|(_, given)| *given);
        let roots = self.app.dialog_roots().filter(|_| !given.is_empty());
        let params = json!({ "values": values, "documentUnits": document_units });
        let run = || self.app.run("prefs.set", params);
        if let Some(roots) = roots.as_ref()
            && !personal.is_empty()
        {
            // Keep both kinds of edits in one save.
            return with_folder_roots(roots.clone(), given.into_iter().map(|(key, _)| key).collect(), run);
        }
        let roots = roots.map(|roots| match file_access::current() {
            Some(current) if !std::sync::Arc::ptr_eq(&current, &roots) => current.intersect(&roots),
            _ => roots,
        });
        file_access::confine(roots.as_ref(), run)
    }
}

impl PreferencesDraft for Live<'_> {
    /// A row set in the window counts even when it shows the value it opened with: a reset of a row a command changed
    /// while the window is open is still applied. The Edit Original app, kept outside the draft, counts too.
    fn differs(&self) -> bool {
        self.w.draft != self.w.opened || !self.w.touched.is_empty() || crate::original_editor::changed(self.app)
    }

    /// The window shows an error as it is, so it is in the interface language.
    fn apply(&mut self) -> Result<(), String> {
        self.apply_draft().map_err(|why| crate::i18n::reason(&why))
    }

    fn cancel(&mut self) {
        crate::original_editor::cancel(self.app);
    }
}

impl Live<'_> {
    /// Applies every preference changed in the window. An error is in English.
    pub(super) fn apply_draft(&mut self) -> Result<(), String> {
        self.w.remember_folder_edits();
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
            .filter(|(k, v)| {
                self.w.edited(k)
                    && (!FOLDER_ROWS.contains(&k.as_str()) || current.get(k) != Some(v))
                    && (!GRID_SIZE_ROWS.contains(&k.as_str()) || current.get(k).and_then(Value::as_f64) != v.as_f64())
                    && (k != "keyHoldDelay"
                        || self.w.explicitly_edited(k)
                        || current.get(k).and_then(Value::as_f64) == self.w.source.get::<Value>(k).as_ref().and_then(Value::as_f64))
            })
            .map(|(key, mut value)| {
                if PREF_GROUPS.contains(&key.as_str()) && !self.w.touched.contains(&key) {
                    let source = self.w.source.get::<Value>(&key);
                    let mut staged = Value::Null;
                    overlay_group_changes(&mut staged, source.as_ref(), &value);
                    value = staged;
                }
                (key, value)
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
                return Err(tl_later!("Agents can't change the agent settings: the person sets them in Preferences › AI Integrations.").into());
            }
            if !given.is_empty() && self.w.automated {
                self.w.draft.set(AGENTS_KEY, &read);
                return Err(tl_later!(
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
            && let Err(e) = self.save_values(values, document_units)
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
            options::set_shared_switch(&mut self.app.ui, "smartGuides", on);
        }
        if let Some(on) = row("__snapToGrid") {
            options::set_shared_switch(&mut self.app.ui, "snapToGrid", on);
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
        self.w.draft.set("__smartGuides", &options::shared_switch(&self.app.ui, "smartGuides"));
        self.w.draft.set("__snapToGrid", &options::shared_switch(&self.app.ui, "snapToGrid"));
        self.w.draft.set("__taskBar", &self.app.ui.task_bar);
        if let Some(agents) = super::agent_settings(self.app) {
            self.w.draft.set(AGENTS_KEY, &agents);
        }
        self.w.opened = self.w.draft.clone();
        self.w.source = self.w.draft.clone();
        self.w.touched.clear();
        self.w.render_threads_before_toggle = None;
        self.w.reset_units = None;
        self.w.sync_strings();
        Ok(())
    }
}
