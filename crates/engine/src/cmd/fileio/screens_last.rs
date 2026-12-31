//! What the Export for Screens window keeps between documents and runs of the app
//! (`Prefs::last_screen_export`): the choices its last export was accepted with. A document's own
//! export settings (`document.exportSettings`) go over them.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::super::Session;
use super::screens::{PASSWORD_REQUIRED, readable_settings, remove_passwords};
use crate::Prefs;

/// The choices that are the window's alone: a document's export settings never hold them.
const WINDOW_KEYS: [&str; 3] = ["tab", "view", "documentFolder"];

/// Settings that are one choice together: a document that has one of them takes none of the group
/// from the last export.
const GROUPS: [&[&str]; 4] =
    [&["formats", "preset"], &["folders", "subfolders"], &["settings", "antiAlias"], &["name", "counterStart", "counterPer", "date"]];

/// Create Sub-folders as the last export left it (`folders` and `subfolders`), for a document whose
/// first export setting is another one; on before any export.
pub(crate) fn first_folders(prefs: &Prefs) -> [(String, Value); 2] {
    let folders = prefs.last_screen_export.get("folders").and_then(Value::as_str).unwrap_or("rows");
    [("folders".into(), json!(folders)), ("subfolders".into(), json!(folders == "rows"))]
}

impl Session {
    /// Keep `choices`, the ones an Export for Screens window was accepted with, for the next
    /// document without export settings. Choices with format rows replace the kept ones, except for
    /// the folder when they name none; choices without rows (an export of 3D assets alone) go over
    /// the kept ones. PDF protection that requires a password is left out.
    pub fn keep_screen_export(&mut self, choices: Map<String, Value>) {
        let mut kept = self.prefs.last_screen_export.clone();
        if choices.contains_key("formats") {
            kept.retain(|key, _| key == "folder");
        }
        kept.extend(choices);
        if !kept.contains_key("folders") {
            kept.extend(first_folders(&self.prefs));
        }
        remove_passwords(&mut kept);
        remove_password_requirements(&mut kept);
        self.prefs.last_screen_export = kept;
    }

    /// The settings Export for Screens and the Asset Export panel show for the active document: its
    /// own export settings, and those of the last accepted export for what it has no setting for.
    /// A document that sets any member of a group inherits none of that group from the last export.
    /// The groups are (`formats`, `preset`), (`folders`, `subfolders`), (`settings`, `antiAlias`), and
    /// (`name`, `counterStart`, `counterPer`, `date`).
    /// When no folder is picked and Export to the Document's Folder is on, the panel uses the
    /// document's folder when available.
    /// A value of a type that the export refuses is left out ([`readable_settings`]).
    pub fn screen_export_settings(&self) -> Map<String, Value> {
        let own = self.active().map(|st| readable_settings(st.doc.export_settings.clone())).unwrap_or_default();
        let has = |key: &str| own.get(key).is_some_and(|v| !v.is_null());
        let decided = |key: &str| GROUPS.iter().find(|group| group.contains(&key)).map_or_else(|| has(key), |group| group.iter().any(|k| has(k)));
        let last = readable_settings(self.prefs.last_screen_export.clone());
        let added: Vec<(String, Value)> = last.into_iter().filter(|(key, _)| !WINDOW_KEYS.contains(&key.as_str()) && !decided(key)).collect();
        let mut all = own;
        all.extend(added);
        all
    }

    /// The folder of the active document's saved path, even if the folder is missing. Returns
    /// `None` for an unsaved document or one in a temporary, cache or cloud storage folder ([`passing_folders`]).
    /// Always `None` on the web, which has no folders to look up.
    pub fn document_export_folder(&self) -> Option<String> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        folder_outside(self.active()?.path.as_deref()?, &passing_folders())
    }
}

/// The absolute folder of the file `path`, unless it is in one of `places` (real paths). A folder that is not there is
/// where the nearest folder above it is.
fn folder_outside(path: &str, places: &[PathBuf]) -> Option<String> {
    let file = std::path::absolute(path).ok()?;
    let folder = file.parent()?;
    let inside = folder.ancestors().find_map(real_path).is_some_and(|real| places.iter().any(|place| real.starts_with(place)));
    (!inside).then(|| folder.to_string_lossy().into_owned())
}

/// The real path of `folder`, the active document's or one the system names; `None` when it is not there. No command
/// names it and nothing in it is read, so the automation roots don't apply; an export checks the folder it writes to.
fn real_path(folder: &Path) -> Option<PathBuf> {
    crate::file_access::unconfined(|| std::fs::canonicalize(folder)).ok()
}

/// Drop security objects that require a password and clear password requirements elsewhere.
fn remove_password_requirements(settings: &mut Map<String, Value>) {
    settings.remove(PASSWORD_REQUIRED);
    if settings.get("security").and_then(Value::as_object).is_some_and(|security| security.contains_key(PASSWORD_REQUIRED)) {
        settings.remove("security");
    }
    settings.values_mut().for_each(remove_password_requirements_in);
}

fn remove_password_requirements_in(value: &mut Value) {
    match value {
        Value::Object(settings) => remove_password_requirements(settings),
        Value::Array(items) => items.iter_mut().for_each(remove_password_requirements_in),
        _ => {}
    }
}

/// The real paths of the folders whose files count as never saved: the system's temporary and cache
/// folders, where mail and browser apps put the files they open, the folders Linux mounts for one
/// session (`/run/user`), and the cloud storage folders the system names.
fn passing_folders() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut places = vec![std::env::temp_dir()];
    if cfg!(windows) {
        places.extend(var("LOCALAPPDATA").map(|local| local.join("Microsoft").join("Windows").join("INetCache")));
        places.extend(["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].into_iter().filter_map(var));
    } else {
        places.extend(["/tmp", "/var/tmp", "/run/user"].map(PathBuf::from));
        places.extend(var("XDG_CACHE_HOME"));
        if let Some(home) = var("HOME") {
            places.push(home.join(".cache"));
            let library = home.join("Library");
            places.extend(["Caches", "Containers", "CloudStorage", "Mobile Documents"].map(|name| library.join(name)));
        }
    }
    places.into_iter().filter(|place| place.is_absolute()).filter_map(|place| real_path(&place)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::screens::{ScreenExportPreset, ScreenExportSettings};
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    /// A session with a new document.
    fn session() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s
    }

    /// The choices of the last export are read as those of a document are: without values of the wrong type.
    #[test]
    fn the_last_exports_values_of_the_wrong_type_are_left_out() {
        let mut s = session();
        s.prefs.last_screen_export = map(json!({"formats": [{"format": "eps", "suffix": 2, "flattener": 5}], "settings": {"png": "transparent"}}));
        let shown = s.screen_export_settings();
        assert_eq!((&shown["formats"], &shown["settings"]), (&json!([{"format": "eps"}]), &json!({})));
    }

    #[test]
    fn a_document_without_settings_takes_the_last_exports_and_its_own_go_over_them() {
        let mut s = session();
        s.keep_screen_export(map(json!({
            "tab": "assets", "documentFolder": true, "folder": "/last", "openLocation": false, "includeBleed": true,
            "folders": "format", "subfolders": false, "name": "<name>-#", "counterStart": 5, "formats": [{"format": "svg"}],
        })));
        let shown = s.screen_export_settings();
        assert_eq!((&shown["openLocation"], &shown["folders"], &shown["counterStart"]), (&json!(false), &json!("format"), &json!(5)));
        assert_eq!(shown["formats"], json!([{"format": "svg"}]));
        assert!(!shown.contains_key("tab") && !shown.contains_key("documentFolder"), "{shown:?}");
        assert!(s.active().unwrap().doc.export_settings.is_empty(), "the document is not changed");

        s.execute("assets.settings.set", &json!({"preset": "mobile", "subfolders": false})).unwrap();
        let st = s.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).export_settings.insert("name".into(), json!("<name>"));
        let shown = s.screen_export_settings();
        assert_eq!((&shown["preset"], &shown["subfolders"], &shown["includeBleed"]), (&json!("mobile"), &json!(false), &json!(true)));
        for other in ["formats", "folders", "counterStart"] {
            assert!(!shown.contains_key(other), "{other} belongs to a choice the document has: {shown:?}");
        }
    }

    /// An export preset without a prefix applied to a document leaves none, whatever prefix the last export had.
    #[test]
    fn an_applied_preset_without_a_prefix_has_none() {
        let mut s = session();
        s.keep_screen_export(map(json!({"prefix": "proof-", "formats": [{"format": "png"}]})));
        assert_eq!(s.screen_export_settings()["prefix"], "proof-");
        s.execute("assets.settings.set", &json!({"exportPreset": "Logo Package"})).unwrap();
        assert_eq!(s.screen_export_settings()["prefix"], "");
        s.prefs
            .screen_export_presets
            .push(ScreenExportPreset { name: "No Prefix".into(), settings: map(json!({"formats": [{"format": "png"}], "prefix": null})) });
        s.execute("assets.settings.set", &json!({"exportPreset": "No Prefix"})).unwrap();
        assert_eq!(s.screen_export_settings()["prefix"], "");
    }

    #[test]
    fn an_export_without_pictures_keeps_the_other_choices() {
        let mut s = session();
        s.keep_screen_export(map(json!({"folder": "/a", "openLocation": true})));
        assert_eq!(s.prefs.last_screen_export["folders"], "rows", "Create Sub-folders is on before any export");
        s.keep_screen_export(map(json!({"folder": "/b", "folders": "none", "subfolders": false, "prefix": "p", "counterStart": 3, "formats": []})));
        s.keep_screen_export(map(json!({"folder": "/c", "openLocation": false})));
        let last = &s.prefs.last_screen_export;
        assert_eq!((&last["folder"], &last["prefix"], &last["folders"]), (&json!("/c"), &json!("p"), &json!("none")));
        // Pictures again: what they do not name is gone, but for the folder.
        s.keep_screen_export(map(json!({"folders": "rows", "subfolders": true, "formats": []})));
        let last = &s.prefs.last_screen_export;
        assert_eq!(last["folder"], "/c");
        assert!(!last.contains_key("counterStart") && !last.contains_key("prefix"), "{last:?}");
    }

    /// Open Location after Export set on its own in a new document leaves Create Sub-folders as the
    /// last export had it.
    #[test]
    fn a_first_setting_keeps_the_last_sub_folders() {
        let mut s = session();
        s.keep_screen_export(map(json!({"folders": "format", "subfolders": false, "formats": []})));
        s.execute("assets.settings.set", &json!({"openLocation": false})).unwrap();
        let own = &s.active().unwrap().doc.export_settings;
        assert_eq!((&own["folders"], &own["subfolders"], &own["openLocation"]), (&json!("format"), &json!(false), &json!(false)));
    }

    #[test]
    fn a_prepared_mesh_export_keeps_the_sub_folders_from_when_it_started() {
        let mut s = session();
        s.keep_screen_export(map(json!({"folders": "format", "subfolders": false})));
        assert!(s.active().unwrap().doc.export_settings.is_empty());
        let prepared = ScreenExportSettings::with_folder(&mut s, "/out", false).unwrap();
        s.keep_screen_export(map(json!({"folders": "rows", "subfolders": true})));
        prepared.remember(&mut s);
        let own = &s.active().unwrap().doc.export_settings;
        assert_eq!((&own["folders"], &own["subfolders"]), (&json!("format"), &json!(false)));
    }

    #[test]
    fn kept_choices_leave_out_pdf_passwords() {
        let mut s = session();
        let key = ["open", "Password"].concat();
        let security = Map::from_iter([(key, json!("sesame"))]);
        let no_password = json!({"printing": "low"});
        s.keep_screen_export(map(json!({
            "formats": [
                {"format": "pdf", "suffix": "-proof", "security": security},
                {"format": "pdf", "security": no_password, "passwordRequired": true},
            ],
            "settings": {"pdf": {"security": security}},
        })));
        let kept = &s.prefs.last_screen_export;
        let row = &kept["formats"][0];
        assert!(row.get("security").is_none(), "{row}");
        assert_eq!(row["suffix"], "-proof");
        let row = &kept["formats"][1];
        assert_eq!(row["security"], no_password);
        assert!(row.get(PASSWORD_REQUIRED).is_none(), "{row}");
        assert!(kept["settings"]["pdf"].get("security").is_none(), "{kept:?}");
    }

    #[test]
    fn the_last_export_is_saved_with_the_preferences() {
        let mut s = session();
        assert!(s.prefs.to_json().get("lastScreenExport").is_none());
        s.keep_screen_export(map(json!({"includeArtboardFill": false, "formats": [{"format": "png", "scale": "2x"}]})));
        let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
        assert_eq!(back.last_screen_export, s.prefs.last_screen_export);
        assert_eq!(back.last_screen_export["formats"][0]["scale"], "2x");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_document_in_a_temporary_folder_or_never_saved_has_no_export_folder() {
        let mut s = session();
        assert_eq!(s.document_export_folder(), None, "never saved");
        let base = vectorcraft_testkit::TempDir::new("document-export-folder");
        let work = base.join("work");
        std::fs::create_dir(&work).unwrap();
        let file = work.join("logo.vectorcraft").to_string_lossy().into_owned();
        s.active_mut().unwrap().path = Some(file.clone());
        assert_eq!(s.document_export_folder(), None, "in the temporary folder");
        assert_eq!(folder_outside(&file, &[]), Some(work.to_string_lossy().into_owned()));
        let real = std::fs::canonicalize(&base).unwrap();
        assert_eq!(folder_outside(&file, &[real.join("work")]), None);
        assert!(folder_outside(&file, &[real.join("wor")]).is_some(), "a folder's name is compared whole");
        let here = std::env::current_dir().unwrap().join("src").to_string_lossy().into_owned();
        assert_eq!(folder_outside("src/logo.vectorcraft", &[]), Some(here), "a path from the working folder");
        let gone = work.join("gone");
        let missing = gone.join("logo.svg");
        assert_eq!(folder_outside(&missing.to_string_lossy(), &[]), Some(gone.to_string_lossy().into_owned()), "the folder is not there");
        assert_eq!(folder_outside(&missing.to_string_lossy(), &[real.join("work")]), None, "the missing folder is inside a place");
    }
}
