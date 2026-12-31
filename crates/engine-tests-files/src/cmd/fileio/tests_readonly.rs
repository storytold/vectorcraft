//! Save errors retain their type without changing the other filesystem writers (#6146).

use std::io::{self, ErrorKind};

use serde_json::json;

use super::{write_file_with, write_save_file_with};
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

/// A document cut short by a save names the copies beside it and in the system's temporary folder when
/// it does not open. Confined reads name only the copies that they may open.
#[test]
fn a_damaged_document_names_the_copies_a_save_left() {
    use crate::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("open-names-copies");
    let name = format!("Cut short {}.vectorcraft", std::process::id());
    let path = dir.join(&name).to_string_lossy().into_owned();
    std::fs::write(&path, b"{\"version\": 1, \"docu").unwrap();
    let open = || Session::new().execute("document.open", &json!({"path": path})).unwrap_err().to_string();
    let plain = open();
    let beside = dir.join(format!(".{name}.1-0.old"));
    let elsewhere = std::env::temp_dir().join(format!(".{name}.1-1.old"));
    std::fs::write(&beside, b"whole").unwrap();
    std::fs::write(&elsewhere, b"whole").unwrap();
    let named = open();
    let roots = AutomationRoots::new(&[&*dir], &[]).unwrap();
    let confined = confine(roots.as_ref(), open);
    std::fs::remove_file(&path).unwrap();
    let missing = open();
    std::fs::remove_file(&elsewhere).unwrap();
    let names = |message: &str| [&beside, &elsewhere].map(|copy| message.contains(copy.to_str().unwrap()));
    assert!(named.starts_with(&plain), "{named}");
    assert_eq!((names(&named), names(&confined)), ([true, true], [true, false]), "{named}\n{confined}");
    assert_eq!(names(&missing), [true, true], "{missing}");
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
