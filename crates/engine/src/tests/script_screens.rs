//! Exporting for screens from a script: `Document.exportForScreens`, `ExportForScreensItemToExport`,
//! the option classes and the file grants the folder goes through.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_screens.rs");

/// The folder goes through the script's file grants: one outside them, and a file given as the
/// folder, throw before anything is written.
#[test]
fn an_unwritable_folder_is_refused() {
    let base = folder("refused");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    std::fs::write(dir.join("taken"), "kept").unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let outside = quoted(&base.join("outside/screens"));
    let e = failure(
        &mut s,
        &base,
        &format!("Folder.userData; app.activeDocument.exportForScreens(new Folder({outside}), ExportForScreensType.SE_PNG24);"),
    );
    assert!(e.contains(DENIED), "{e}");
    assert!(!base.join("outside/screens").exists());
    let taken = quoted(&dir.join("taken"));
    let e =
        failure(&mut s, &base, &format!("Folder.userData; app.activeDocument.exportForScreens(new Folder({taken}), ExportForScreensType.SE_PNG24);"));
    assert!(e.contains(crate::script::files::NOT_FOLDER), "{e}");
    assert_eq!(std::fs::read_to_string(dir.join("taken")).unwrap(), "kept");
    assert_eq!(names(&base.join("outside")), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(base);
}
