//! App-owned nightly profile specification for [`craft_nightly`]: describes VectorCraft's stable
//! directories, forbidden environment variables, portable markers, folder-only profile entries, and
//! extra installation/package boundaries so a nightly profile never overlaps stable state.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use craft_nightly::AppProfileSpec;

use crate::prefs_dir::profile::{PORTABLE_DATA_DIR, PORTABLE_MARKERS};

const STABLE_DIR_NAMES: [&str; 2] = ["VectorCraft", "vectorcraft"];

const FORBIDDEN_ENV_VARS: [&str; 2] = ["VECTORCRAFT_CONFIG_DIR", "VECTORCRAFT_NO_PREFS"];

const PROFILE_FOLDERS: [&str; 19] = [
    "Data Recovery",
    "Fonts",
    "Font List",
    "logs",
    "Launch",
    "Color Profiles",
    "Plug-ins",
    "Scripts",
    "Startup Scripts",
    "Metadata Templates",
    "New Document Profiles",
    "Proof Setups",
    "Script Data",
    "PDF Presets",
    "Swatches",
    "Graphic Styles",
    "Symbols",
    "Brushes",
    "Libraries",
];

/// Builds VectorCraft's [`AppProfileSpec`] for [`craft_nightly`].
pub fn app_profile_spec() -> AppProfileSpec {
    AppProfileSpec {
        app_id: vectorcraft_ui_egui::os_window::SETTINGS_APP_ID,
        display_name: vectorcraft_ui_egui::os_window::APP_NAME,
        stable_dir_names: &STABLE_DIR_NAMES,
        stable_package_id: vectorcraft_ui_egui::os_window::APP_ID,
        nightly_package_id: vectorcraft_ui_egui::os_window::NIGHTLY_PACKAGE_ID,
        profile_root_env: None,
        forbidden_env_vars: &FORBIDDEN_ENV_VARS,
        portable_markers: &PORTABLE_MARKERS,
        folder_only_entries: &PROFILE_FOLDERS,
        extra_forbidden_roots: extra_forbidden_roots(),
    }
}

fn non_empty_abs(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    let value = env(key)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn extra_forbidden_roots() -> Vec<PathBuf> {
    extra_forbidden_roots_with(|key| std::env::var_os(key), std::env::current_exe().ok().as_deref())
}

fn extra_forbidden_roots_with(env: impl Fn(&str) -> Option<OsString>, exe: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = non_empty_abs(&env, "LOCALAPPDATA") {
            roots.push(local.join("Programs").join("ArtCraft").join("VectorCraft"));
        }
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = non_empty_abs(&env, key) {
                roots.push(base.join("ArtCraft").join("VectorCraft"));
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = non_empty_abs(&env, "HOME") {
            roots.push(home.join(".var").join("app").join(vectorcraft_ui_egui::os_window::APP_ID));
        }
        for entry in ["/usr/bin/vectorcraft", "/usr/local/bin/vectorcraft", "/opt/vectorcraft"] {
            roots.push(PathBuf::from(entry));
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = non_empty_abs(&env, "HOME") {
            let library = home.join("Library");
            roots.push(library.join("Preferences").join(format!("{}.plist", vectorcraft_ui_egui::os_window::APP_ID)));
            roots.push(library.join("Saved Application State").join(format!("{}.savedState", vectorcraft_ui_egui::os_window::APP_ID)));
            roots.push(home.join("Applications").join("VectorCraft.app"));
        }
        roots.push(PathBuf::from("/Applications/VectorCraft.app"));
    }

    if let Some(exe) = exe {
        if let Some(parent) = exe.parent() {
            roots.push(parent.join(PORTABLE_DATA_DIR));
        }
        #[cfg(target_os = "macos")]
        if let Some(bundle_parent) = exe.ancestors().find(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app"))).and_then(Path::parent)
        {
            roots.push(bundle_parent.join(PORTABLE_DATA_DIR));
        }
    }

    roots
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    #[cfg(unix)]
    use std::path::PathBuf;

    use craft_nightly::validate_and_prepare_root;

    use super::{FORBIDDEN_ENV_VARS, PROFILE_FOLDERS, STABLE_DIR_NAMES, app_profile_spec, extra_forbidden_roots_with};
    use crate::prefs_dir::profile::{PORTABLE_DATA_DIR, PORTABLE_MARKERS};

    #[test]
    fn spec_preserves_vectorcraft_invariants() {
        let spec = app_profile_spec();
        assert_eq!(spec.app_id, "vectorcraft");
        assert_eq!(spec.display_name, "VectorCraft");
        assert_eq!(spec.stable_dir_names, &STABLE_DIR_NAMES);
        assert_eq!(spec.stable_package_id, "ai.storyteller.vectorcraft");
        assert_eq!(spec.nightly_package_id, "ai.storyteller.vectorcraft.nightly");
        assert_eq!(spec.profile_root_env, None);
        assert_eq!(spec.forbidden_env_vars, &FORBIDDEN_ENV_VARS);
        assert_eq!(spec.portable_markers, &PORTABLE_MARKERS);
        assert_eq!(spec.folder_only_entries, &PROFILE_FOLDERS);
    }

    #[test]
    fn extra_forbidden_roots_fences_platform_installs_and_portable_data() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let exe = tmp.path().join("install/vectorcraft");
        let roots = extra_forbidden_roots_with(
            |key| match key {
                "HOME" | "LOCALAPPDATA" | "ProgramFiles" => Some(home.clone().into_os_string()),
                _ => None,
            },
            Some(&exe),
        );
        assert!(roots.contains(&tmp.path().join("install").join(PORTABLE_DATA_DIR)));

        #[cfg(target_os = "windows")]
        {
            assert!(roots.contains(&home.join("Programs").join("ArtCraft").join("VectorCraft")));
            assert!(roots.contains(&home.join("ArtCraft").join("VectorCraft")));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert!(roots.contains(&home.join(".var/app/ai.storyteller.vectorcraft")));
            assert!(roots.contains(&PathBuf::from("/usr/bin/vectorcraft")));
            assert!(roots.contains(&PathBuf::from("/usr/local/bin/vectorcraft")));
            assert!(roots.contains(&PathBuf::from("/opt/vectorcraft")));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(roots.contains(&home.join("Library/Preferences/ai.storyteller.vectorcraft.plist")));
            assert!(roots.contains(&home.join("Library/Saved Application State/ai.storyteller.vectorcraft.savedState")));
            assert!(roots.contains(&home.join("Applications/VectorCraft.app")));
            assert!(roots.contains(&PathBuf::from("/Applications/VectorCraft.app")));
        }
    }

    #[test]
    fn nightly_profile_reopens_after_saving_settings_and_enforces_folder_only_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("nightly-reopen");
        let mut spec = app_profile_spec();
        spec.forbidden_env_vars = &[];

        let canonical = validate_and_prepare_root(&private, &spec).unwrap();
        assert_eq!(canonical, fs::canonicalize(&private).unwrap());

        for name in ["config.toml", "instance.json", "Color Settings.json", "app.ron"] {
            fs::write(canonical.join(name), b"saved profile data").unwrap();
        }
        for name in PROFILE_FOLDERS {
            fs::create_dir(canonical.join(name)).unwrap();
        }
        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), canonical);
        for name in ["config.toml", "instance.json", "Color Settings.json", "app.ron"] {
            assert_eq!(fs::read(canonical.join(name)).unwrap(), b"saved profile data", "{name} remains intact after reopen");
        }

        for name in PROFILE_FOLDERS {
            let path = canonical.join(name);
            fs::remove_dir(&path).unwrap();
            fs::write(&path, b"not a directory").unwrap();
            assert!(validate_and_prepare_root(&private, &spec).is_err(), "{name} must stay a directory");
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_inside_profile_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("nightly");
        fs::create_dir_all(&private).unwrap();
        let external = tmp.path().join("stable-document");
        fs::write(&external, b"stable bytes").unwrap();

        let mut spec = app_profile_spec();
        spec.forbidden_env_vars = &[];

        for name in ["Data Recovery", "Swatches"] {
            let alias = private.join(name);
            std::os::unix::fs::symlink(&external, &alias).unwrap();
            assert!(validate_and_prepare_root(&private, &spec).is_err(), "{name} alias");
            fs::remove_file(&alias).unwrap();
        }
        assert_eq!(fs::read(&external).unwrap(), b"stable bytes");
    }

    #[test]
    fn non_empty_abs_ignores_empty_and_relative_values() {
        let env = |key: &str| match key {
            "EMPTY" => Some(OsString::new()),
            "RELATIVE" => Some(OsString::from("relative/path")),
            _ => None,
        };
        assert!(super::non_empty_abs(&env, "EMPTY").is_none());
        assert!(super::non_empty_abs(&env, "RELATIVE").is_none());
        assert!(super::non_empty_abs(&env, "MISSING").is_none());
    }
}
