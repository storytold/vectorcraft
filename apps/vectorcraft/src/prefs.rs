//! The preferences file: opened before the window, sampled while the app runs and saved on exit.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use craft::settings::{LegacyFile, LoadReport, Location, OpenOptions, SectionError, SettingsStore, SharedSettings};
use craft::window::restore::{FILE_NAME as PLACEMENT_FILE, Store};
use vectorcraft_ui_egui::{AppSettings, from_app, parse_legacy};

use super::{VectorcraftApp, prefs_dir};

/// The file the settings were kept in before `config.toml`.
const LEGACY_FILE: &str = "ui.json";

/// The DrawCraft folder (the project's former name), read once if there are no VectorCraft
/// preferences yet, so settings survive the rename.
fn legacy_dir() -> Option<PathBuf> {
    prefs_dir::profile::prefs_dir(true)
}

/// Parses the one `ui.json` slot of a legacy import: its bytes, or why it could not be read.
fn parse_legacy_slot(slots: &[Result<Option<&[u8]>, &std::io::Error>]) -> Result<(AppSettings, Vec<SectionError>), String> {
    match slots.first() {
        Some(Ok(Some(bytes))) => parse_legacy(bytes),
        Some(Err(e)) => Err(e.to_string()),
        _ => Err("the preferences file is missing".to_string()),
    }
}

/// Where the log files live: `logs` in the preferences folder (see `logging`).
pub(crate) fn log_dir() -> Option<PathBuf> {
    Some(prefs_dir::prefs_dir()?.join("logs"))
}

/// Runs without preferences (`VECTORCRAFT_NO_PREFS`, agents' test runs) neither read nor write them.
pub(crate) fn prefs_enabled() -> bool {
    std::env::var_os("VECTORCRAFT_NO_PREFS").is_none()
}

/// The saved window placement (the framework's `window.json`) of a launch without a nightly
/// profile: beside `config.toml` in `profile.rs`'s folder, so a portable copy keeps it in its
/// `VectorCraftData` folder. A run without preferences keeps it in memory.
pub(crate) fn placement_store() -> Store {
    let dir = prefs_dir::prefs_dir().filter(|_| prefs_enabled());
    let old = dir.as_deref().and_then(|dir| old_placement_file(dir, prefs_dir::profile::selected_platform_prefs_dir().as_deref()));
    placement_store_in(dir, old)
}

/// Where earlier builds kept the window placement of the platform's settings folder `dir`: in a
/// `vectorcraft` folder in the same parent. `platform` is that folder only when this launch selected
/// it, so `None` for any other folder (portable, `VECTORCRAFT_CONFIG_DIR`, even one naming the same
/// path), whose placement was already kept in it, and when the two names are one folder (Linux).
fn old_placement_file(dir: &Path, platform: Option<&Path>) -> Option<PathBuf> {
    let old = dir.with_file_name("vectorcraft");
    (platform == Some(dir) && old != dir).then(|| old.join(PLACEMENT_FILE))
}

/// [`placement_store`] for the preferences folder `dir`, or in memory without one. A store with no
/// saved windows takes the ones in `old`, the file an earlier build kept them in, when there is one
/// (a case-sensitive volume, where `vectorcraft` and `VectorCraft` are two folders).
fn placement_store_in(dir: Option<PathBuf>, old: Option<PathBuf>) -> Store {
    let Some(dir) = dir else { return Store::in_memory() };
    let mut store = Store::at(&dir.join(PLACEMENT_FILE));
    if store.keys().next().is_none()
        && let Some(old) = old.filter(|old| old.is_file())
    {
        let old = Store::at(&old);
        for key in old.keys() {
            if let Some(placement) = old.get(key) {
                store.set(key, &placement);
            }
        }
    }
    store
}

/// The saved preferences, opened before the window (they hold its size and position). The folder is
/// `profile.rs`'s; the old `ui.json` files are read once when there is no `config.toml` yet. A run
/// without preferences keeps them in memory.
pub(crate) fn open_store() -> (SharedSettings<AppSettings>, LoadReport) {
    let (location, legacy) = match prefs_dir::prefs_dir().filter(|_| prefs_enabled()) {
        Some(dir) => {
            let file = |dir: PathBuf| LegacyFile { paths: vec![dir.join(LEGACY_FILE)], parse: parse_legacy_slot };
            let legacy = std::iter::once(file(dir.clone())).chain(legacy_dir().map(file)).collect();
            (Location::Dir(dir), legacy)
        }
        None => (Location::Memory, Vec::new()),
    };
    let (store, report) = SettingsStore::open_with(OpenOptions::new(location).legacy(legacy));
    (SharedSettings::new(store), report)
}

pub(crate) fn load_prefs(app: &mut VectorcraftApp, store: &SharedSettings<AppSettings>) {
    if !prefs_enabled() {
        return;
    }
    let ui = store.lock().get().ui.clone();
    app.ui = ui.sanitized();
    vectorcraft_ui_egui::prefs_dialog::restore(app);
    vectorcraft_ui_egui::workspaces::sync_units(app);
}

/// How often [`save_tick`] samples the UI state for changes.
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// Once per frame: hand the store the current settings when a preference was confirmed (#1747) or
/// every [`SAVE_EVERY`] (the workspace, panels, toolbars and the other UI settings change without
/// the dialog, #4625), then let the store write what it holds. The store decides when to write and
/// merges another window's changes; a sample equal to what it holds saves nothing.
pub(crate) fn save_tick(app: &mut VectorcraftApp, store: &SharedSettings<AppSettings>, now: Instant) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let confirmed = app.take_prefs_changed();
    let sample = {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        let sample = confirmed || last.is_none_or(|t| now.duration_since(t) >= SAVE_EVERY);
        if sample {
            *last = Some(now);
        }
        sample
    };
    let mut store = store.lock();
    if sample && store.is_persistent() {
        store.set(from_app(app));
    }
    store.tick(now);
}

/// On exit: save the app's last state, with what changed since the last sample.
pub(crate) fn flush(app: &VectorcraftApp, store: &SharedSettings<AppSettings>) {
    let mut store = store.lock();
    if !store.is_persistent() {
        return;
    }
    store.set(from_app(app));
    // Preferences are best effort: a failed write is logged, never fatal at exit.
    if let Err(e) = store.flush() {
        log::warn!("the preferences were not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// One VectorCraft window: its store over the folder and its app, as loaded from it.
    struct Window {
        store: SettingsStore<AppSettings>,
        app: VectorcraftApp,
    }

    impl Window {
        fn open(dir: &Path) -> Self {
            let (store, _) = SettingsStore::<AppSettings>::open_at(dir);
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.ui = store.get().ui.clone();
            Window { store, app }
        }

        fn save(&mut self) {
            self.store.set(from_app(&self.app));
            self.store.flush().unwrap();
        }

        fn set_sets(&mut self, names: &[&str]) {
            self.app.ui.actions = craft::automation::actions::ActionList::new();
            for name in names {
                self.app.ui.actions.new_set(name).unwrap();
            }
        }
    }

    fn temp() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("vc-prefs-").tempdir().unwrap()
    }

    fn saved(dir: &Path) -> AppSettings {
        SettingsStore::<AppSettings>::open_at(dir).0.get().clone()
    }

    fn set_names(settings: &AppSettings) -> Vec<String> {
        settings.ui.actions.sets().into_iter().map(str::to_string).collect()
    }

    /// The status line and open palette reset at start: a window that has them up neither saves
    /// them nor writes over another window's setting it did not change.
    #[test]
    fn what_a_start_resets_is_left_out() {
        let dir = temp();
        Window::open(dir.path()).save();
        let (mut first, mut second) = (Window::open(dir.path()), Window::open(dir.path()));
        second.store.update(|s| s.ui.status_bar = false);
        second.store.flush().unwrap();
        first.app.ui.status = "Saved".to_string();
        first.app.ui.palette_query = "find".to_string();
        first.save();
        let back = saved(dir.path());
        assert!(!back.ui.status_bar, "the other window's setting survives");
        assert!(back.ui.status.is_empty() && back.ui.palette_query.is_empty(), "nothing a start resets is written");
    }

    /// The current Actions set is saved by name: another window inserting a set before it does not
    /// make a different set current.
    #[test]
    fn the_current_action_set_follows_its_set_in_the_merged_list() {
        let dir = temp();
        let mut base = Window::open(dir.path());
        base.set_sets(&["A", "B", "C"]);
        base.save();
        let (mut chooser, mut inserter) = (Window::open(dir.path()), Window::open(dir.path()));
        chooser.app.ui.action_set = Some("C".to_string());
        chooser.save();
        inserter.set_sets(&["Z", "A", "B", "C"]);
        inserter.save();
        let back = saved(dir.path());
        assert_eq!(back.ui.action_set.as_deref(), Some("C"));
        assert_eq!(set_names(&back), ["Z", "A", "B", "C"]);
    }

    /// The engine preferences as the saved file holds them.
    fn saved_prefs(dir: &Path) -> vectorcraft_engine::Prefs {
        serde_json::from_value(saved(dir).ui.engine_prefs).unwrap()
    }

    /// Save for Web's settings, whose unset sizes and artboard are nulls in JSON, are saved and
    /// read back, and the preferences save after them (#11310).
    #[test]
    fn save_for_web_settings_are_saved() {
        let dir = temp();
        let mut window = Window::open(dir.path());
        let web = vectorcraft_engine::cmd::webexport::WebSettings { quality: 42, ..Default::default() };
        window.app.session.prefs.web_export_settings = Some(web.clone());
        window.save();
        assert_eq!(saved_prefs(dir.path()).web_export_settings, Some(web));
    }

    /// A null inside a saved value leaves its key out of the file, and an array holding one leaves
    /// the array out, so it reads as its default; a non-finite number, a null in JSON, too (#11310).
    #[test]
    fn nulls_inside_saved_values_leave_their_keys_out() {
        let dir = temp();
        let mut window = Window::open(dir.path());
        let pen = serde_json::json!({"gone": null, "kept": 2, "list": [1, null], "inner": {"gone": null, "kept": true}});
        window.app.session.prefs.tool_settings.insert("pen".into(), pen.as_object().unwrap().clone());
        window.app.session.prefs.keyboard_increment = f64::NAN;
        window.app.ui.svg_options = serde_json::json!({"gone": null, "kept": "a", "rows": [{"gone": null}]});
        window.save();
        let prefs = saved_prefs(dir.path());
        assert_eq!(serde_json::Value::Object(prefs.tool_settings["pen"].clone()), serde_json::json!({"kept": 2, "inner": {"kept": true}}));
        assert_eq!(prefs.keyboard_increment, vectorcraft_engine::Prefs::default().keyboard_increment);
        assert_eq!(saved(dir.path()).ui.svg_options, serde_json::json!({"kept": "a", "rows": [{}]}));
    }

    /// An action step without params, or with nulls among them, is saved and reads back as it was
    /// (#11310).
    #[test]
    fn action_steps_with_nulls_are_saved() {
        use craft::automation::actions::{Action, ActionStep};
        let dir = temp();
        let mut window = Window::open(dir.path());
        window.set_sets(&["Set"]);
        let with_nulls = serde_json::json!({"design": null, "angles": [null, 45]});
        let steps = vec![ActionStep::new("view.zoomIn", serde_json::Value::Null), ActionStep::new("graph.marker", with_nulls.clone())];
        let mut action = Action::new("Nulls", steps);
        action.set = Some("Set".to_string());
        window.app.ui.actions.push(action).unwrap();
        window.save();
        let back = saved(dir.path());
        let action = back.ui.actions.action(0).unwrap();
        assert_eq!(action.steps[0].params, serde_json::Value::Null);
        assert_eq!(action.steps[1].params, with_nulls);
    }

    /// A window saved through the store at 640 × 480 points.
    fn placed() -> craft::behavior::placement::Placement {
        craft::behavior::placement::Placement::new([640.0, 480.0], 1.0)
    }

    /// The window placement is kept in the preferences folder it is given, a portable copy's
    /// `VectorCraftData` included, and not in the platform's settings folder (#11249).
    #[test]
    fn the_window_placement_is_kept_in_the_preferences_folder() {
        let dir = temp();
        let portable = dir.path().join(crate::prefs_dir::profile::PORTABLE_DATA_DIR);
        let mut store = placement_store_in(Some(portable.clone()), None);
        assert_eq!(store.path(), Some(portable.join(PLACEMENT_FILE).as_path()));
        store.set(craft::window::restore::MAIN, &placed());
        assert!(store.save().unwrap());
        let back = placement_store_in(Some(portable), None);
        assert_eq!(back.get(craft::window::restore::MAIN), Some(placed()));
    }

    /// A run without preferences reads and writes no window placement.
    #[test]
    fn a_run_without_preferences_keeps_the_placement_in_memory() {
        let mut store = placement_store_in(None, None);
        assert_eq!(store.path(), None);
        store.set(craft::window::restore::MAIN, &placed());
        assert!(!store.save().unwrap(), "nothing is written");
    }

    /// Only the platform's own settings folder looks for an earlier build's placement, beside it in
    /// `vectorcraft`; a portable or `VECTORCRAFT_CONFIG_DIR` folder does not, even one named `VectorCraft`.
    #[test]
    fn only_the_platform_folder_looks_for_the_old_placement() {
        let platform = Path::new("/home/Application Support/VectorCraft");
        assert_eq!(old_placement_file(platform, Some(platform)), Some(PathBuf::from("/home/Application Support/vectorcraft").join(PLACEMENT_FILE)));
        let chosen = Path::new("/elsewhere/VectorCraft");
        assert_eq!(old_placement_file(chosen, Some(platform)), None);
        let linux = Path::new("/home/.config/vectorcraft");
        assert_eq!(old_placement_file(linux, Some(linux)), None, "one folder");
    }

    /// The placement an earlier build saved in the old file is taken when the preferences folder has
    /// none, and written to the preferences folder with the next save.
    #[test]
    fn the_placement_in_the_old_folder_is_taken_when_there_is_none() {
        let dir = temp();
        let old = dir.path().join("old").join(PLACEMENT_FILE);
        let mut earlier = Store::at(&old);
        earlier.set(craft::window::restore::MAIN, &placed());
        earlier.save().unwrap();
        let prefs = dir.path().join("VectorCraft");
        let mut store = placement_store_in(Some(prefs.clone()), Some(old));
        assert_eq!(store.get(craft::window::restore::MAIN), Some(placed()));
        assert!(store.save().unwrap(), "the taken placement is written to the preferences folder");
        assert!(prefs.join(PLACEMENT_FILE).is_file());
    }

    /// A placement already saved in the preferences folder is kept over the old file's.
    #[test]
    fn a_saved_placement_is_not_replaced_by_the_old_folders() {
        let dir = temp();
        let old = dir.path().join("old").join(PLACEMENT_FILE);
        let mut earlier = Store::at(&old);
        earlier.set(craft::window::restore::MAIN, &placed());
        earlier.save().unwrap();
        let prefs = dir.path().join("VectorCraft");
        let mut saved = placement_store_in(Some(prefs.clone()), None);
        let mine = craft::behavior::placement::Placement::new([800.0, 600.0], 2.0);
        saved.set(craft::window::restore::MAIN, &mine);
        saved.save().unwrap();
        assert_eq!(placement_store_in(Some(prefs), Some(old)).get(craft::window::restore::MAIN), Some(mine));
    }

    /// The window that did not choose keeps the other's choice, still by name after it deleted the
    /// set before it.
    #[test]
    fn the_other_windows_current_action_set_follows_its_set() {
        let dir = temp();
        let mut base = Window::open(dir.path());
        base.set_sets(&["A", "B", "C"]);
        base.save();
        let (mut chooser, mut deleter) = (Window::open(dir.path()), Window::open(dir.path()));
        deleter.set_sets(&["B", "C"]);
        deleter.save();
        chooser.app.ui.action_set = Some("C".to_string());
        chooser.save();
        let back = saved(dir.path());
        assert_eq!(back.ui.action_set.as_deref(), Some("C"));
        assert_eq!(set_names(&back), ["B", "C"]);
    }
}
