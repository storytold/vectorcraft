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

/// A save of one file, streamed (native) or encoded first (SVG), leaves a read-only file as it is. The document can
/// still be saved under another name.
#[test]
fn a_save_leaves_a_read_only_file_as_it_is() {
    let dir = vectorcraft_testkit::TempDir::new("save-readonly-file");
    for format in ["vectorcraft", "svg"] {
        let path = dir.join(format!("Poster.{format}")).to_string_lossy().into_owned();
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
        session.execute("file.saveAs", &json!({"path": path})).unwrap();
        let before = std::fs::read(&path).unwrap();
        session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let saved = session.execute("document.save", &json!({}));
        let dirty = session.doc().unwrap().is_dirty();
        let elsewhere = dir.join(format!("Copy.{format}")).to_string_lossy().into_owned();
        let saved_elsewhere = session.execute("file.saveAs", &json!({"path": elsewhere}));
        std::fs::set_permissions(&path, original).unwrap();
        let error = saved.unwrap_err();
        assert!(matches!(&error, EngineError::ReadOnlyLocation(why) if why.starts_with(&path)), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "{format}");
        assert!(dirty, "{format}: the edit is not saved");
        saved_elsewhere.unwrap();
        assert_ne!(std::fs::read(&elsewhere).unwrap(), before, "{format}: the edit is in the other file");
        assert_eq!(session.doc().unwrap().path.as_deref(), Some(elsewhere.as_str()));
    }
}

/// A read-only file is refused before anything is encoded for it, also one that another program put at a name that was
/// free when it was picked.
#[test]
fn a_read_only_file_is_refused_before_the_save_is_encoded() {
    let dir = vectorcraft_testkit::TempDir::new("save-readonly-early");
    for was_free in [false, true] {
        let path = dir.join(format!("Poster-{was_free}.svg")).to_string_lossy().into_owned();
        if was_free {
            vectorcraft_engine::cmd::fileio::expect_new(&path);
        }
        std::fs::write(&path, b"theirs").unwrap();
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let mut filled = false;
        let refused = write_save_file_with(&path, &mut |w| {
            filled = true;
            w.write_all(b"ours")
        });
        std::fs::set_permissions(&path, original).unwrap();
        vectorcraft_engine::cmd::fileio::settle_new(&path);
        let refused = refused.unwrap_err();
        assert!(matches!(refused, EngineError::ReadOnlyLocation(_)), "the name was free: {was_free}: {refused}");
        assert!(!filled, "the name was free: {was_free}");
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    }
}

/// A file made read-only while its save is being written is left as it is too.
#[test]
fn a_file_made_read_only_during_its_save_is_left_as_it_is() {
    let dir = vectorcraft_testkit::TempDir::new("save-readonly-meanwhile");
    let path = dir.join("Poster.svg").to_string_lossy().into_owned();
    std::fs::write(&path, b"old").unwrap();
    let original = std::fs::metadata(&path).unwrap().permissions();
    let result = write_save_file_with(&path, &mut |w| {
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly)?;
        w.write_all(b"new")
    });
    std::fs::set_permissions(&path, original).unwrap();
    let error = result.unwrap_err();
    assert!(matches!(&error, EngineError::ReadOnlyLocation(why) if why.starts_with(&path)), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "the unfinished file is removed");
}

/// The file is found in its folder also when the folder moves within the write folder during the save.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_file_made_read_only_in_a_moved_folder_is_left_as_it_is() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("save-readonly-moved");
    let (inside, moved) = (dir.join("inside"), dir.join("moved"));
    std::fs::create_dir(&inside).unwrap();
    let path = inside.join("Poster.svg").to_string_lossy().into_owned();
    std::fs::write(&path, b"old").unwrap();
    let original = std::fs::metadata(&path).unwrap().permissions();
    let root: &std::path::Path = &dir;
    let roots = AutomationRoots::new(&[], &[root]).unwrap();
    let result = confine(roots.as_ref(), || {
        write_save_file_with(&path, &mut |w| {
            std::fs::rename(&inside, &moved)?;
            let mut readonly = original.clone();
            readonly.set_readonly(true);
            std::fs::set_permissions(moved.join("Poster.svg"), readonly)?;
            w.write_all(b"new")
        })
    });
    let kept = std::fs::read(moved.join("Poster.svg")).unwrap();
    std::fs::set_permissions(moved.join("Poster.svg"), original).unwrap();
    let error = result.unwrap_err();
    assert!(matches!(&error, EngineError::ReadOnlyLocation(why) if why.starts_with(&path)), "{error}");
    assert_eq!(kept, b"old");
    assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 1, "the unfinished file is removed");
}

/// The checks take a path as text. A folder that moves to a path that is not text gets no file, and a link with a
/// path that is text leads into such a folder.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_moved_to_a_path_that_is_not_text_keeps_its_file() {
    use std::os::unix::ffi::OsStrExt as _;
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("save-moved-not-text");
    let (inside, moved, link) = (dir.join("inside"), dir.join(std::ffi::OsStr::from_bytes(b"moved-\xff")), dir.join("link"));
    std::fs::create_dir(&inside).unwrap();
    std::fs::write(inside.join("Poster.svg"), b"old").unwrap();
    let root: &std::path::Path = &dir;
    let roots = AutomationRoots::new(&[], &[root]).unwrap();
    let result = confine(roots.as_ref(), || {
        write_save_file_with(&inside.join("Poster.svg").to_string_lossy(), &mut |w| {
            std::fs::rename(&inside, &moved)?;
            w.write_all(b"new")
        })
    });
    let error = result.unwrap_err();
    assert!(error.to_string().ends_with("the folder moved while the file was written"), "{error}");
    assert_eq!(std::fs::read(moved.join("Poster.svg")).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 1, "the unfinished file is removed");
    std::os::unix::fs::symlink(&moved, &link).unwrap();
    for name in ["Poster.svg", "New.svg"] {
        confine(roots.as_ref(), || write_save_file_with(&link.join(name).to_string_lossy(), &mut |w| w.write_all(b"new"))).unwrap();
        assert_eq!(std::fs::read(moved.join(name)).unwrap(), b"new", "{name}");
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
