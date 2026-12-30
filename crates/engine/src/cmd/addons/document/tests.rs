//! Document Tools' commands: the timestamped copy's name and place with the document left as it
//! was, symbols made of layers, a folder of images traced, and bad params refused.

use std::path::{Path, PathBuf};

use serde_json::json;
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../tests/support/cmd/addons/document/tests.rs");

#[test]
fn flood_fill_refuses_isolation_without_an_edit_and_is_disabled() {
    let mut s = boards();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.isolate", &json!({"id": group})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(NodeId(group)));
    let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone());
    let info = crate::find_command(FLOOD).unwrap().info(&s);
    assert!(!info.enabled);
    assert!(info.disabled_reason.unwrap().contains("exit isolation mode"));
    for params in [json!({}), json!({"layer": "Layer 1"}), json!({"layer": "Paper", "all": true})] {
        let error = super::flood_fill::flood_fill_artboards(&mut s, &params).unwrap_err().to_string();
        assert!(error.contains("exit isolation mode"), "{error}");
        let error = s.execute(FLOOD, &params).unwrap_err().to_string();
        assert!(error.contains("exit isolation mode"), "{error}");
        let st = s.doc().unwrap();
        assert_eq!(*st.doc, *before.0);
        assert_eq!(st.selection, before.1);
        assert_eq!(st.history.undo.len(), before.2);
        assert_eq!(s.paint, before.3);
        assert_eq!(st.isolation, Some(NodeId(group)));
    }
}

#[test]
fn flood_fill_action_batch_rejects_non_object_params_at_preflight() {
    let mut s = boards();
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.paint.clone());
    for params in [json!([]), json!([{}]), json!(5), json!(true), json!("all")] {
        let batch = json!({"commands": [{"command": FLOOD, "params": params}]});
        for error in [s.check_params("action.batch", &batch).unwrap_err(), s.execute("action.batch", &batch).unwrap_err()] {
            let error = error.to_string();
            assert!(error.contains("action step 1 (`addon.document.floodFillArtboards`)"), "{error}");
            assert!(error.contains("the params must be an object"), "{error}");
        }
        assert_eq!(*s.doc().unwrap().doc, *before.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), before.1);
        assert_eq!(s.paint, before.2);
    }
}

/// A file that another program makes at the chosen name before the save writes it is kept, and the save
/// takes the next number, for a file written as it is encoded and for one encoded first.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_made_at_the_chosen_name_is_kept_and_the_save_takes_the_next_number() {
    use crate::cmd::fileio::{SaveMode, expects_new};

    for (mode, format) in [(SaveMode::Copy, "vectorcraft"), (SaveMode::Copy, "svg"), (SaveMode::Save, "svg")] {
        let dir = vectorcraft_testkit::TempDir::new("document-tools-late");
        let (first, second) = (dir.join(format!("late.{format}")), dir.join(format!("late-2.{format}")));
        // The name is free when it is looked up, and taken right after that.
        let taken = |path: &str| {
            if Path::new(path) == first {
                std::fs::write(path, "theirs").unwrap();
            }
            false
        };
        let mut s = boards();
        let folder = dir.as_path().to_string_lossy();
        let (path, _) = super::save_numbered(&mut s, mode, [&folder, "late", format], json!({"format": format}), &taken).unwrap();
        assert_eq!(Path::new(&path), second, "{mode:?} {format}");
        assert_eq!(std::fs::read(&first).unwrap(), b"theirs", "{mode:?} {format}");
        assert_ne!(std::fs::read(&second).unwrap(), b"theirs", "{mode:?} {format}");
        assert!(!expects_new(&first.to_string_lossy()), "{mode:?} {format}: the name is not noted for later saves");
        let own = (mode == SaveMode::Save).then_some(second.as_path());
        assert_eq!(s.doc().unwrap().path.as_deref().map(Path::new), own, "{mode:?} {format}");
    }
}

/// A link to a missing file that another program makes at the chosen name is kept as a file is: the save
/// takes the next number and creates nothing where the link leads.
#[cfg(unix)]
#[test]
fn a_link_made_at_the_chosen_name_is_kept_and_the_save_takes_the_next_number() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-late-link");
    let (first, missing) = (dir.join("late.svg"), dir.join("missing.svg"));
    let taken = |path: &str| {
        if Path::new(path) == first && std::fs::symlink_metadata(path).is_err() {
            std::os::unix::fs::symlink(&missing, path).unwrap();
        }
        false
    };
    let mut s = boards();
    let folder = dir.as_path().to_string_lossy();
    let mode = crate::cmd::fileio::SaveMode::Copy;
    let (path, _) = super::save_numbered(&mut s, mode, [&folder, "late", "svg"], json!({"format": "svg"}), &taken).unwrap();
    assert_eq!(Path::new(&path), dir.join("late-2.svg"));
    assert_eq!(std::fs::read_link(&first).unwrap(), missing);
    assert!(!missing.exists());
}

/// A file that another program makes at the name of an artboard's file, after the names were looked up,
/// is kept, and the copy, whose main file is written by then, is reported as incomplete.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_made_at_an_artboards_name_is_kept_and_the_copy_is_an_error() {
    use crate::cmd::fileio::{COPY_INCOMPLETE, SaveMode};

    let dir = vectorcraft_testkit::TempDir::new("document-tools-late-board");
    let main = dir.join("late.vectorcraft");
    let theirs = std::cell::RefCell::new(None);
    let taken = |path: &str| {
        if Path::new(path) != main && theirs.borrow().is_none() {
            std::fs::write(path, "theirs").unwrap();
            *theirs.borrow_mut() = Some(PathBuf::from(path));
        }
        false
    };
    let mut s = boards();
    let folder = dir.as_path().to_string_lossy();
    let params = json!({"format": "vectorcraft", "separateArtboards": true});
    let error = super::save_numbered(&mut s, SaveMode::Copy, [&folder, "late", "vectorcraft"], params, &taken).unwrap_err().to_string();
    assert!(error.contains(COPY_INCOMPLETE), "{error}");
    assert!(main.is_file());
    assert_eq!(std::fs::read(theirs.borrow().as_ref().unwrap()).unwrap(), b"theirs");
}

/// A folder that another program makes at the name of an artboard's file before anything is written
/// takes the name: the copy takes the next number for all of its files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_folder_made_at_an_artboards_name_moves_the_copy_to_the_next_number() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-late-folder");
    let main = dir.join("late.vectorcraft");
    let theirs = std::cell::RefCell::new(None);
    let taken = |path: &str| {
        if Path::new(path) != main && theirs.borrow().is_none() {
            std::fs::create_dir(path).unwrap();
            *theirs.borrow_mut() = Some(PathBuf::from(path));
            return false;
        }
        Path::new(path).exists()
    };
    let mut s = boards();
    let folder = dir.as_path().to_string_lossy();
    let params = json!({"format": "vectorcraft", "separateArtboards": true});
    let mode = crate::cmd::fileio::SaveMode::Copy;
    let (path, saved) = super::save_numbered(&mut s, mode, [&folder, "late", "vectorcraft"], params, &taken).unwrap();
    assert_eq!(Path::new(&path), dir.join("late-2.vectorcraft"));
    assert_eq!(saved["files"].as_array().unwrap().len(), 4, "{saved}");
    assert!(!main.exists(), "nothing is written under the first number");
    assert!(theirs.borrow().as_ref().unwrap().is_dir());
}

/// When every number is taken, the first one only after it was looked up once, the save is an error and
/// the document is as it was: no file of its own, and still modified.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_that_finds_every_name_taken_leaves_the_document_as_it_was() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-all-taken");
    let looked_up = std::cell::Cell::new(false);
    let taken = |_: &str| looked_up.replace(true);
    let mut s = boards();
    let folder = dir.as_path().to_string_lossy();
    let mode = crate::cmd::fileio::SaveMode::Save;
    let error = super::save_numbered(&mut s, mode, [&folder, "late", "vectorcraft"], json!({"format": "vectorcraft"}), &taken).unwrap_err();
    assert!(error.to_string().contains(super::RESULT_NAMES_TAKEN), "{error}");
    let st = s.doc().unwrap();
    assert_eq!((st.path.as_deref(), st.is_dirty()), (None, true));
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0, "nothing written");
}

/// A folder too big to list in full is refused rather than traced in part.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_refuses_a_folder_it_cannot_list_in_full() {
    let dir = folder("batch-trace-big");
    let src = dir.join("in");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..=super::batch_trace::MAX_FILES * 2 {
        std::fs::write(src.join(format!("note-{i}.txt")), "").unwrap();
    }
    png(&src.join("logo.png"), true);
    let mut s = Session::new();
    let e = s.execute("addon.document.batchTraceFolder", &json!({"folder": src, "destinationFolder": dir.join("out")})).unwrap_err();
    assert!(e.to_string().contains("more than"), "{e}");
    assert!(!dir.join("out").exists(), "nothing traced");
    let _ = std::fs::remove_dir_all(&dir);
}
