use std::path::Path;

use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::plugin_files::*;

#[cfg(any(unix, windows))]
mod tests {
    use std::path::PathBuf;

    use super::*;

    include!("../../../engine/src/tests/support/cmd/plugin_files/tests.rs");
    include!("../../../engine/src/tests/support/cmd/plugin_files/tests_refused.rs");

    #[test]
    fn a_picked_file_opens_with_its_own_name_and_size() {
        let dir = Dir::new("plain");
        let f = Session::new().open_plugin_file(&dir.file("art.bin")).unwrap();
        assert_eq!((f.name(), f.size()), ("art.bin", 1));
    }

    #[test]
    fn folders_and_missing_files_are_refused() {
        let dir = Dir::new("kinds");
        let s = Session::new();
        assert_eq!(refused(&s, &dir.0), Some(PickError::NotPlain));
        assert!(matches!(refused(&s, &dir.0.join("none.bin")), Some(PickError::Io(_))));
    }

    /// The grants, the stored modules and everything else in the settings folder are refused, and so
    /// is one of them under a name outside the folder; a file beside the folder is not.
    #[test]
    fn the_apps_own_files_are_refused_under_any_name() {
        let dir = Dir::new("own");
        let (config, grants) = (dir.file("settings/config.toml"), dir.file("settings/Plug-ins/grants.json"));
        let (module, beside) = (dir.file("store/org.example.wasm"), dir.file("settings-notes.txt"));
        let mut s = Session::new();
        s.keep_from_plugins(dir.0.join("settings"));
        s.keep_from_plugins(dir.0.join("not made yet"));
        s.attach_plugin_store(dir.0.join("store"));
        for own in [&config, &grants, &module] {
            assert_eq!(refused(&s, own), Some(PickError::OwnData), "{}", own.display());
        }
        assert_eq!(refused(&s, &beside), None);
        for (at, own) in [&config, &grants, &module].into_iter().enumerate() {
            let alias = dir.0.join(format!("alias {at}.txt"));
            std::fs::hard_link(own, &alias).unwrap();
            assert_eq!(refused(&s, &alias), Some(PickError::OwnData), "{}", own.display());
        }
        let twice = dir.0.join("settings-notes 2.txt");
        std::fs::hard_link(&beside, &twice).unwrap();
        assert_eq!(refused(&s, &twice), None, "another name of a file of the user's own");
    }

    /// The folder is recognized through a link to it, and through a link to a folder above it.
    #[cfg(unix)]
    #[test]
    fn a_linked_settings_folder_is_recognized() {
        let dir = Dir::new("linked");
        dir.file("real/settings/config.toml");
        std::os::unix::fs::symlink(dir.0.join("real/settings"), dir.0.join("settings")).unwrap();
        std::os::unix::fs::symlink(dir.0.join("real"), dir.0.join("above")).unwrap();
        let mut s = Session::new();
        s.keep_from_plugins(dir.0.join("settings"));
        for path in ["real/settings/config.toml", "settings/config.toml", "above/settings/config.toml"] {
            assert_eq!(refused(&s, &dir.0.join(path)), Some(PickError::OwnData), "{path}");
        }
    }

    /// The recovery copies are refused. A folder the preference names may be the user's own too, so
    /// only the copies' own folders in it are.
    #[test]
    fn recovery_copies_are_refused() {
        let dir = Dir::new("recovery");
        let (copy, notes) = (dir.file("chosen/12-34/Art.vectorcraft"), dir.file("chosen/notes.txt"));
        let own = dir.file("app/readme.txt");
        let mut s = Session::new();
        s.recovery.set_default_folder(Some(dir.0.join("app").to_string_lossy().into_owned()));
        assert_eq!(refused(&s, &own), Some(PickError::OwnData));
        assert_eq!(refused(&s, &copy), None);
        s.prefs.recovery_folder = dir.0.join("chosen").to_string_lossy().into_owned();
        assert_eq!(refused(&s, &copy), Some(PickError::OwnData));
        assert_eq!(refused(&s, &notes), None);
        assert_eq!(refused(&s, &own), Some(PickError::OwnData), "copies kept before the preference changed");
    }

    /// A session confined to read roots opens no file outside them.
    #[test]
    fn read_roots_hold_for_picked_files() {
        let dir = Dir::new("roots");
        let (inside, outside) = (dir.file("in/art.bin"), dir.file("out/art.bin"));
        let roots = crate::file_access::AutomationRoots::new(&[&dir.0.join("in")], &[]).unwrap();
        crate::file_access::confine(roots.as_ref(), || {
            let s = Session::new();
            assert_eq!(refused(&s, &inside), None);
            assert!(matches!(refused(&s, &outside), Some(PickError::Access(_))));
        });
    }
}
