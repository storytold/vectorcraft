//! Save errors retain their type without changing the other filesystem writers (#6146).

use std::io::{self, ErrorKind};

use serde_json::json;

use super::{SaveMode, access, save_plan, save_with, write_file_with, write_save_file_with};
use crate::{EngineError, READ_ONLY_LOCATION, Session};

#[test]
fn readonly_error_is_typed_and_other_writers_keep_their_error() {
    let dir = vectorcraft_testkit::TempDir::new("save-refusal");
    let path = dir.join("Poster.vectorcraft").to_string_lossy().into_owned();
    for kind in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem, ErrorKind::StorageFull, ErrorKind::NotFound, ErrorKind::Other] {
        let typed = write_save_file_with(&path, &mut |_| Err(io::Error::new(kind, "injected"))).unwrap_err();
        let ordinary = write_file_with(&path, &mut |_| Err(io::Error::new(kind, "injected"))).unwrap_err();
        let reason = format!("{path}: injected");
        assert!(matches!(&ordinary, EngineError::Other(_)));
        assert_eq!(ordinary.to_string(), reason);
        if matches!(kind, ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) {
            assert!(matches!(&typed, EngineError::ReadOnlyLocation(_)));
            assert_eq!(typed.to_string(), format!("{READ_ONLY_LOCATION}: {reason}"));
        } else {
            assert!(matches!(&typed, EngineError::Other(_)));
            assert_eq!(typed.to_string(), reason);
        }
        assert!(!std::path::Path::new(&path).exists());
    }
}

#[test]
fn readonly_sidecar_leaves_every_save_destination_unchanged() {
    let dir = vectorcraft_testkit::TempDir::new("save-readonly-sidecar");
    for format in ["vectorcraft", "eps"] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
        let path = dir.join(format!("Poster.{format}")).to_string_lossy().into_owned();
        let params = if format == "eps" { json!({"path": path, "useArtboards": true}) } else { json!({"path": path, "separateArtboards": true}) };
        let saved = session.execute("file.saveAs", &params).unwrap();
        let files: Vec<_> = saved["files"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
        assert!(files.len() > 1);
        let before: Vec<_> = files.iter().map(std::fs::read).collect::<std::io::Result<_>>().unwrap();
        session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
        let doc = session.doc().unwrap().doc.clone();
        let sidecar = files.last().unwrap();
        let original = std::fs::metadata(sidecar).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(sidecar, readonly).unwrap();
        let result = session.execute("file.saveAs", &params);
        std::fs::set_permissions(sidecar, original).unwrap();
        let error = result.unwrap_err();
        assert!(matches!(error, EngineError::ReadOnlyLocation(_)), "{error}");
        for (file, bytes) in files.iter().zip(before) {
            assert_eq!(std::fs::read(file).unwrap(), bytes, "{file}");
        }
        assert_eq!(*session.doc().unwrap().doc, *doc);
        assert!(session.doc().unwrap().is_dirty());
    }
}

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

#[cfg(unix)]
#[test]
fn confined_exclusive_writer_rechecks_the_open_directory_before_placement() {
    use crate::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("exclusive-confined");
    let dir = std::fs::canonicalize(&dir).unwrap();
    let root = dir.join("root");
    let outside = dir.join("outside");
    std::fs::create_dir_all(root.join("inside")).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let roots = AutomationRoots::new(&[], &[&root]).unwrap();
    let path = root.join("inside/export.svg");
    let result = confine(roots.as_ref(), || {
        super::write_new_file_with(&path.to_string_lossy(), |f| {
            use std::io::Write;
            f.write_all(b"new export")?;
            std::fs::rename(root.join("inside"), outside.join("moved"))
        })
    });
    assert!(result.is_err(), "a directory moved outside the roots received the export");
    assert!(std::fs::read_dir(outside.join("moved")).unwrap().next().is_none(), "staged content must be cleaned up");
}
