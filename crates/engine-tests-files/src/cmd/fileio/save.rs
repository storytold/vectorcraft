use vectorcraft_engine::cmd::fileio::{dialog_folder, templates_dialog_folder};

mod tests_folders {
    use std::path::PathBuf;

    /// #4122: File → Open starts in the folder of the last opened file.
    #[test]
    fn dialog_folder_is_the_nearest_existing_parent() {
        let base = std::env::temp_dir().join(format!("vc-open-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("poster.svg");
        assert_eq!(super::dialog_folder(&file.to_string_lossy()).map(PathBuf::from), Some(base.clone()));
        let missing = base.join("gone").join("card.ai");
        assert_eq!(super::dialog_folder(&missing.to_string_lossy()).map(PathBuf::from), Some(base.clone()));
        assert!(super::dialog_folder("poster.svg").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #703: the Templates folder a dialog starts in exists: made when missing, else the nearest
    /// folder above it.
    #[test]
    fn the_templates_dialog_folder_exists() {
        let base = std::env::temp_dir().join(format!("vc-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut prefs = crate::Prefs::default();
        let wanted = base.join("Modelli").join("VectorCraft Templates");
        prefs.templates_folder = wanted.to_string_lossy().into_owned();
        assert_eq!(super::templates_dialog_folder(&prefs).map(PathBuf::from), Some(wanted.clone()));
        assert!(wanted.is_dir(), "made");
        // A file in the way: the nearest folder that exists.
        std::fs::write(base.join("blocked"), b"x").unwrap();
        prefs.templates_folder = base.join("blocked").join("Templates").to_string_lossy().into_owned();
        assert_eq!(super::templates_dialog_folder(&prefs).map(PathBuf::from), Some(base.clone()));
        // Automation that may not write there makes no folder.
        let outside = base.join("Outside").join("Templates");
        prefs.templates_folder = outside.to_string_lossy().into_owned();
        std::fs::create_dir_all(base.join("Allowed")).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[&base], &[&base.join("Allowed")]).unwrap().unwrap();
        crate::file_access::confine(Some(&roots), || super::templates_dialog_folder(&prefs));
        assert!(!outside.exists(), "not made");
        let _ = std::fs::remove_dir_all(&base);
    }
}
