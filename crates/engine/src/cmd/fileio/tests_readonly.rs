//! Save errors retain their type without changing the other filesystem writers (#6146).

use std::io::{self, ErrorKind};

use serde_json::json;

use super::{SaveMode, access, save_plan, save_with};
use crate::{EngineError, Session};

#[test]
fn readonly_export_file_leaves_every_export_destination_unchanged() {
    let dir = vectorcraft_testkit::TempDir::new("export-readonly-sidecar");
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
    let doc = session.doc().unwrap().doc.clone();
    let enc = super::Encoded { files: vec![(None, b"new main".to_vec()), (Some(1), b"new board".to_vec())], ..Default::default() };
    let path = dir.join("Poster.svg").to_string_lossy().into_owned();
    let files: Vec<String> = enc.named(&doc, &path).into_iter().map(|(p, _)| p).collect();
    assert_eq!(files.len(), 2);
    for file in &files {
        std::fs::write(file, b"old").unwrap();
    }
    let sidecar = &files[1];
    let original = std::fs::metadata(sidecar).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(sidecar, readonly).unwrap();
    let result = super::write_encoded(Some(&path), "Poster.svg", &doc, &enc, json!({}), None);
    std::fs::set_permissions(sidecar, original).unwrap();
    let error = result.unwrap_err();
    assert!(matches!(error, EngineError::ReadOnlyLocation(_)), "{error}");
    for file in &files {
        assert_eq!(std::fs::read(file).unwrap(), b"old", "{file}");
    }
}

/// The writer of an export asks once more just before it replaces the file, which can have become read-only
/// while the export was written.
#[test]
fn an_export_leaves_a_file_that_became_read_only_meanwhile() {
    let dir = vectorcraft_testkit::TempDir::new("export-readonly-meanwhile");
    let path = dir.join("Poster.svg").to_string_lossy().into_owned();
    std::fs::write(&path, b"old").unwrap();
    let original = std::fs::metadata(&path).unwrap().permissions();
    let result = access::write_file_with(&path, &mut |w| {
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly)?;
        w.write_all(b"new")
    });
    std::fs::set_permissions(&path, original).unwrap();
    let error = result.unwrap_err();
    assert!(matches!(error, EngineError::ReadOnlyLocation(_)), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
}

#[test]
fn readonly_failed_save_keeps_document_and_options() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    let st = session.doc_mut().unwrap();
    st.path = Some("Poster.svg".into());
    st.format = "svg";
    st.save_options = json!({"decimals": 3}).as_object().unwrap().clone();
    let before = serde_json::to_value(&*st.doc).unwrap();
    let options = st.save_options.clone();
    let plan = save_plan(&session, SaveMode::Save, &json!({"modified": null})).unwrap();
    let e = save_with(&mut session, plan, |path, _| Err(access::save_write_error(path, io::Error::from(ErrorKind::PermissionDenied)))).unwrap_err();
    assert!(matches!(e, EngineError::ReadOnlyLocation(_)));
    let st = session.doc().unwrap();
    assert_eq!(st.path.as_deref(), Some("Poster.svg"));
    assert_eq!(st.format, "svg");
    assert_eq!(st.save_options, options);
    assert!(st.is_dirty());
    assert_eq!(serde_json::to_value(&*st.doc).unwrap(), before);
}
