//! Export for Screens, driven through the dialog host headlessly: the fields it opens on (defaults,
//! then the document's last settings, and the artboards the Artboard tool has selected), the
//! artboard choice, Format Settings, desktop folders, the export on the background thread and web
//! downloads.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp, background};

include!("../../../ui-egui/src/tests/support/dialogs/tests_screens.rs");

/// Commit failures preserve unreadable preset folder privacy, while explicit destinations stay visible.
#[test]
fn background_write_errors_hide_only_unreadable_preset_folders() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    for given in [false, true] {
        for existing in [false, true] {
            let (mut app, _) = app(1, false);
            let dir = vectorcraft_testkit::TempDir::new("preset-commit-error");
            let (read, write) = (dir.join("read"), dir.join("write"));
            std::fs::create_dir(&read).unwrap();
            std::fs::create_dir(&write).unwrap();
            let folder = write.to_string_lossy().replace('\\', "/");
            let path = write.join("Artboard-1.svg");
            if existing {
                std::fs::write(&path, b"old picture").unwrap();
            }
            app.run("document.exportPresets.save", json!({"name": "Kept", "settings": {"folder": folder, "formats": [{"format": "svg"}]}})).unwrap();
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            app.services.write_shared = Some(Arc::new(|p, _| Err(format!("{p}: disk full"))));
            app.services.write_new = Some(Arc::new(|p, _| Err(format!("{p}: disk full"))));
            let mut params = json!({"exportPreset": "Kept"});
            if given {
                params["folder"] = json!(folder);
            }
            let roots = AutomationRoots::new(&[read.as_path()], &[write.as_path()]).unwrap();
            confine(roots.as_ref(), || app.run("file.exportForScreens", params)).unwrap();
            background::wait_all(&mut app);
            if existing {
                crate::tests::picks::answer_replace(&mut app, true);
                background::wait_all(&mut app);
                assert_eq!(std::fs::read(&path).unwrap(), b"old picture");
            } else {
                assert!(!path.exists());
            }
            assert!(app.ui.status.contains("disk full"), "{}", app.ui.status);
            assert_eq!(app.ui.status.contains(&folder), given, "{}", app.ui.status);
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}

/// Both writer contracts preserve the failed file's name without repeating an existing path prefix.
#[test]
fn background_write_errors_name_the_failed_file_once() {
    for named in [false, true] {
        for existing in [false, true] {
            let (mut app, _) = app(1, false);
            let dir = vectorcraft_testkit::TempDir::new("screens-write-error-name");
            let folder = dir.to_string_lossy().replace('\\', "/");
            let path = dir.join("Artboard-1.svg");
            if existing {
                std::fs::write(&path, b"old picture").unwrap();
            }
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            let message = Arc::new(move |p: &str| if named { format!("{p}: disk full") } else { "disk full".to_string() });
            let error = message.clone();
            app.services.write_shared = Some(Arc::new(move |p, _| Err(error(p))));
            app.services.write_new = Some(Arc::new(move |p, _| Err(message(p))));
            app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
            background::wait_all(&mut app);
            if existing {
                crate::tests::picks::answer_replace(&mut app, true);
                background::wait_all(&mut app);
                assert_eq!(std::fs::read(&path).unwrap(), b"old picture");
            } else {
                assert!(!path.exists());
            }
            let name = path.file_name().unwrap().to_string_lossy();
            assert_eq!(app.ui.status.matches(name.as_ref()).count(), 1, "{}", app.ui.status);
            assert!(app.ui.status.contains("disk full"));
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}

/// The first replacement question keeps the same snapshot with either export preference.
#[test]
fn the_initial_screen_question_retains_the_prepared_artwork() {
    for worker in [false, true] {
        for outcome in ["accept", "cancel", "fail"] {
            let (mut app, _) = app(1, false);
            background_export(&mut app, worker);
            let dir = vectorcraft_testkit::TempDir::new("screens-first-question-snapshot");
            let target = dir.join("Artboard-1.svg");
            std::fs::write(&target, b"other artwork").unwrap();
            app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
            app.services.write_shared = Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
            app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            let r = app.run("file.exportForScreens", json!({"folder": dir.to_str().unwrap(), "formats": [{"format": "svg"}]})).unwrap();
            assert_eq!(r["pending"], "replaceFiles");
            app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
            if outcome == "fail" {
                std::fs::remove_file(&target).unwrap();
                std::fs::create_dir(&target).unwrap();
            }
            crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
            background::wait_all(&mut app);
            if outcome == "accept" {
                let svg = std::fs::read_to_string(&target).unwrap();
                assert!(svg.contains("red") || svg.contains("#ff0000"), "{svg}");
                assert!(!svg.contains("#0000ff"));
            } else if outcome == "cancel" {
                assert_eq!(std::fs::read(&target).unwrap(), b"other artwork");
            } else {
                assert!(target.is_dir() && app.ui.status.contains("Artboard-1.svg"));
            }
        }
    }
}

/// Different rows cannot commit different images to one destination through folder aliases.
#[cfg(unix)]
#[test]
fn screen_exports_reject_aliased_output_destinations_before_commit() {
    for mode in ["separate", "alias", "late-alias", "failure"] {
        let (mut app, _) = app(1, false);
        background_export(&mut app, false);
        let dir = vectorcraft_testkit::TempDir::new("screens-output-alias");
        let a = dir.join("A");
        let b = dir.join("B");
        std::fs::create_dir(&a).unwrap();
        if mode == "alias" {
            std::os::unix::fs::symlink(&a, &b).unwrap();
        } else if mode != "late-alias" {
            std::fs::create_dir(&b).unwrap();
        }
        let linked = std::sync::atomic::AtomicBool::new(false);
        let (first, second) = (a.clone(), b.clone());
        app.services.exists = Some(Arc::new(move |path| {
            if mode == "late-alias"
                && std::path::Path::new(path).parent() == Some(second.as_path())
                && !linked.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                std::os::unix::fs::symlink(&first, &second).unwrap();
            }
            std::path::Path::new(path).exists()
        }));
        if mode == "failure" {
            app.services.write_new = Some(Arc::new(|_, _| Err("screen write refused".into())));
        }
        let result = app.run(
            "file.exportForScreens",
            json!({"folder": dir.to_str().unwrap(), "subfolders": true,
            "formats": [{"format": "png", "scale": "1x", "suffix": "", "folder": "A"},
                        {"format": "png", "scale": "2x", "suffix": "", "folder": "B"}]}),
        );
        if mode == "separate" {
            let files = result.unwrap()["files"].as_array().unwrap().clone();
            assert_eq!(files.len(), 2);
            let first = image::open(files[0].as_str().unwrap()).unwrap();
            let second = image::open(files[1].as_str().unwrap()).unwrap();
            assert!(second.width() > first.width());
        } else {
            let error = result.unwrap_err();
            assert!(error.contains(if mode == "failure" { "screen write refused" } else { "same file" }), "{error}");
            assert!(std::fs::read_dir(&a).unwrap().next().is_none());
            assert!(app.session.active().unwrap().doc.export_settings.is_empty());
        }
    }
}
