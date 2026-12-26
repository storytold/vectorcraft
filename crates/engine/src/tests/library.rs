//! The Libraries panel's libraries (#745): making, renaming and deleting them, adding graphics,
//! colours and text styles from the selection, using them in another document, and keeping them
//! in files across sessions.

use serde_json::{Value, json};

use crate::*;

include!("support/library.rs");

/// Saving while a dialog previews a change writes the drawing without the preview, and writes nothing
/// when that drawing has no unsaved changes.
#[test]
fn a_dialog_preview_is_no_change_to_a_library_graphic() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let preview = |s: &mut Session| {
        let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        s.begin_interaction("Transform").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (false, true);
        s.preview("object.move", &json!({"ids": [id.0], "dx": 500, "dy": 0})).unwrap();
    };
    let (before, saves) = (graphic(&s, "Brand"), s.libraries.saves());
    preview(&mut s);
    run(&mut s, "document.save", json!({}));
    assert_eq!((s.libraries.saves(), graphic(&s, "Brand")), (saves, before), "the previewed drawing has no unsaved changes");
    assert!(s.in_interaction() && s.doc().unwrap().is_dirty(), "the preview goes on, unsaved");
    s.cancel_interaction().unwrap();
    assert!(!s.doc().unwrap().is_dirty());

    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    preview(&mut s);
    run(&mut s, "document.save", json!({}));
    let after = graphic(&s, "Brand");
    assert_eq!(s.libraries.saves(), saves + 1);
    assert!(after.width > 100.0 && after.width < 200.0, "{}: the graphic has the rectangle, not the preview", after.width);
    run(&mut s, "document.save", json!({}));
    assert_eq!(s.libraries.saves(), saves + 1, "the drawing is saved");
    s.cancel_interaction().unwrap();
    assert!(!s.doc().unwrap().is_dirty());

    // A change that is no edit, made during the interaction, goes with it when it is canceled.
    s.begin_interaction("Transform").unwrap();
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(1));
    s.cancel_interaction().unwrap();
    run(&mut s, "document.save", json!({}));
    assert!(!s.doc().unwrap().is_dirty(), "the document counts as saved");
    assert_eq!(s.libraries.saves(), saves + 1, "with nothing to write");
}

/// A library whose file could not be read again is not written: the change that makes it too large
/// is undone, and the export is refused.
#[test]
fn a_library_too_large_to_read_again_is_not_written() {
    let dir = std::env::temp_dir().join(format!("vc-libraries-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "library.create", json!({"name": "Full"}));
    run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "name": "Red"}));
    let file = dir.join("Full.vclibrary");
    let before = std::fs::read(&file).unwrap();
    let max = &crate::cmd::library::MAX_FILE_IN_TEST;
    let usual = max.replace(before.len() as u64);
    let refused = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_err().to_string();
    let e = refused(&mut s, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    assert_eq!(run(&mut s, "library.get", json!({}))["colors"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    run(&mut s, "library.export", json!({}));
    // Without a folder the library stays small enough to export, too.
    let mut t = session();
    run(&mut t, "library.create", json!({"name": "Full"}));
    run(&mut t, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "name": "Red"}));
    let e = refused(&mut t, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    max.set(before.len() as u64 - 1);
    let e = refused(&mut s, "library.export", json!({}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    max.set(usual);
    let _ = std::fs::remove_dir_all(&dir);
}
