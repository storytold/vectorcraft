//! The preferences' runtime half: carrying the engine preferences in the UI state, restoring them
//! after a load, and pushing the UI-side ones into the renderer and the toolbar each frame.

use serde_json::{Map, Value};
use vectorcraft_engine::cmd::prefscmds::{CONFINED_FOLDERS, GPU_PREFERENCES, outside_range, spec};
use vectorcraft_engine::{Prefs, UnreadPreference};

use crate::VectorcraftApp;
use crate::i18n::LangExt as _;
use crate::theme::Brightness;

/// Copy the engine prefs into `UiState` so the host persists them with the UI state.
pub fn snapshot(app: &mut VectorcraftApp) {
    app.ui.engine_prefs = app.session.prefs.to_json();
}

/// Read the engine preferences saved in the UI state and report unreadable values in the log and status bar.
fn read_saved(app: &mut VectorcraftApp) -> Prefs {
    let (prefs, unread, notes) = match &app.ui.engine_prefs {
        Value::Object(saved) => {
            let (prefs, unread) = Prefs::from_saved(saved);
            let notes: Vec<String> = unread.iter().map(|u| unread_preference_warning(u, saved)).collect();
            (prefs, unread, notes)
        }
        Value::Null => return Prefs::default(),
        _ => {
            log::warn!("the saved engine preferences are not a table, so they are not read");
            app.status_first("The saved preferences could not be read, so the defaults are used");
            return Prefs::default();
        }
    };
    if !unread.is_empty() {
        log::warn!("saved preferences with a value that can't be read: {}", unread_preferences_log(&unread));
        // Each goes before the ones already shown, so the last goes first.
        for note in notes.into_iter().rev() {
            app.status_first(note);
        }
    }
    prefs
}

/// The keys in `unread` with how many entries each left out. The user's names of the entries stay out of the log.
pub(super) fn unread_preferences_log(unread: &[UnreadPreference]) -> String {
    let line = |u: &UnreadPreference| match u.entries.len() {
        0 => u.key.clone(),
        n => format!("{} ({n} left out)", u.key),
    };
    unread.iter().map(line).collect::<Vec<_>>().join(", ")
}

/// Describe the effect of an unreadable value in the preferences `saved` on the preference it belongs to.
pub(super) fn unread_preference_warning(unread: &UnreadPreference, saved: &Map<String, Value>) -> String {
    let key = unread.key.as_str();
    let name_of = |key| spec(key).map_or(key, |s| s.label);
    if !unread.entries.is_empty() {
        let name = name_of(key);
        let entries = unread.entries.join(", ");
        return format!("Some saved entries of {name} could not be read, so they are left out or have their defaults: {entries}");
    }
    if saved.get(key).is_some_and(|value| outside_range(key, value)) {
        let name = name_of(key);
        return format!("The saved value of {name} is outside its range, so its default is used");
    }
    match key {
        "toolSettingsVersion" | "defaultsVersion" => format!("The saved value of {name} could not be read", name = name_of(key)),
        record if CONFINED_FOLDERS.contains(&record) => {
            let name = name_of(record.trim_end_matches("Confined"));
            format!("The saved value of {name} could not be read, so the folder is not read until it is cleared and set again")
        }
        _ => format!("The saved value of {name} could not be read, so its default is used", name = name_of(key)),
    }
}

/// Restore engine prefs from `UiState` after the host loaded saved UI state, and hand its shortcut set to the key
/// stage.
pub fn restore(app: &mut VectorcraftApp) {
    crate::shortcut_editor::use_active_set(app);
    let mut p = read_saved(app);
    if app.ui.engine_prefs.is_null() {
        // Older preference files: keep the saved brightness.
        p.ui_brightness = app.ui.brightness.id().into();
    }
    // Older preference files kept the interface language with the UI state; English was the
    // default there, so only another language is carried over (onto an unset preference).
    if let Some(code) = app.ui.legacy_language.take()
        && p.interface_language == "auto"
        && code != "en"
        && crate::i18n::Lang::from_code(&code).is_some()
    {
        p.interface_language = code;
    }
    // 0.5.0 saved its default, `powerSaving`, which Automatic replaced (#502): any value this
    // version doesn't offer reads as the default, as the desktop app reads it at startup.
    if !GPU_PREFERENCES.iter().any(|(v, _)| *v == p.gpu_preference) {
        p.gpu_preference = Prefs::default().gpu_preference;
    }
    // The Graphic Styles panel starts with no style selected, so the symbolism tools start with none too.
    p.tool_settings.remove(vectorcraft_tools::settings::SYMBOLISM_STYLE);
    app.session.apply_prefs(p);
}

/// What the host last pushed that needs a restart of something when it changes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Applied {
    threads: i32,
}

/// User Interface › Canvas Color: the canvas around the artboards, or `None` to match the
/// interface brightness. The greys keep the white page's edge in view (#663).
pub(crate) fn canvas_color(key: &str) -> Option<egui::Color32> {
    match key {
        "white" => Some(egui::Color32::WHITE),
        "lightGray" => Some(egui::Color32::from_gray(0xc8)),
        "mediumGray" => Some(egui::Color32::from_gray(0x96)),
        "darkGray" => Some(egui::Color32::from_gray(0x5a)),
        _ => None,
    }
}

/// Per frame: push UI-side preferences into the renderer and the toolbar when they change. The
/// theme, the UI scale and Show Tool Tips reach the framework through the frame's root values.
pub fn apply_runtime(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let p = &app.session.prefs;
    if let Some(b) = Brightness::parse(&p.ui_brightness)
        && b != app.ui.brightness
    {
        app.ui.brightness = b;
    }
    let want = Applied { threads: p.render_threads };
    // The first push only records: the renderer starts with the saved count.
    if app.applied_prefs.replace(want).is_some_and(|prev| prev != want) {
        vectorcraft_render::set_default_threads(u16::try_from(want.threads).ok());
        app.canvas.renderer.threads = vectorcraft_render::default_threads();
        app.canvas.worker = None;
        app.canvas.worker_started = false;
        app.canvas.key = None;
        app.canvas.isolation_frame = None;
    }
    let touch = ctx.input(|i| i.has_touch_screen());
    if touch != app.touch_screen {
        app.touch_screen = touch;
        crate::workspaces::sync_touch_workspace(app, touch);
    }
}
