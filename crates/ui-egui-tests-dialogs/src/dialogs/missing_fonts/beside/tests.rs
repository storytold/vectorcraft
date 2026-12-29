use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::host::Jobs;
use craft::ui::dialog::{DialogHost, dialog_id};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::findfiles::{Rules, real_path};
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_text::FontDb;

use super::*;
use crate::dialogs::missing_fonts::KIND;
use crate::tests_folder::Folder;

include!("../../../../../ui-egui/src/tests/support/dialogs/missing_fonts/beside/tests.rs");

#[test]
fn finishing_a_font_read_names_files_outside_the_callers_roots_by_file_name() {
    let family = "Besidescope A";
    let (root, mut app, _) = opened("scope", &[family], &[], false);
    let (_other_root, _other_app, _) = opened("scope-other", &[family], &[family], true);
    let own = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 2.000", "BesideScopeA-Regular")).unwrap();
    std::fs::write(root.join("Fonts").join("Own.ttf"), own).unwrap();

    let roots = AutomationRoots::new(&[root.as_ref()], &[]).unwrap().unwrap();
    confine(Some(&roots), || ask(&app, json!(true))).unwrap();
    confirm(&mut app);
    let (_, notes) = app.ui.status_notes.as_ref().unwrap();
    assert!(notes.iter().any(|note| note.contains("is drawn from Besidescope A.ttf,")), "{notes:?}");
}

#[cfg(unix)]
#[test]
fn a_linked_fonts_folder_is_offered_for_search_only() {
    let (root, mut app, doc) = opened("linked", &["Besidelink On"], &[], false);
    let ctx = app.ui_ctx().clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);
    app.run("file.close", json!({})).unwrap();
    let folder = root.join("Fonts");
    let target = root.join("LinkedFonts");
    std::fs::rename(&folder, &target).unwrap();
    std::os::unix::fs::symlink(&target, &folder).unwrap();
    open(&mut app, &doc);

    let f = fields(&app).expect("the font is missing");
    assert_eq!(f["fontsNextToDocument"], json!(folder));
    assert_eq!(f["canUseForDocument"], json!(false));
    assert!(ask(&app, json!(true)).is_err());
}

#[test]
fn a_queued_export_keeps_the_fonts_of_a_closed_document() {
    let family = "BesideexportA";
    let (root, mut app, _) = opened("export", &[family], &[family], true);
    assert_eq!(missing(&mut app), json!(0));
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let wrote = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let written = wrote.clone();
    app.services.write_shared = Some(Arc::new(move |_, bytes| {
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(FontDb::global().has_family(family), "the font is available during export");
        written.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }));

    let r = crate::io::export(&mut app, Some("pdf"), Some(root.join("out.pdf").to_string_lossy().into_owned()), &json!({})).unwrap();
    assert_eq!(r["background"], true);
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(app.session.documents().is_empty());
    assert!(FontDb::global().has_family(family), "the queued export still uses the font");

    std::thread::spawn(move || held.run_one()).join().unwrap();
    assert!(wrote.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!FontDb::global().has_family(family), "the finished export released the font");
    crate::background::poll(&mut app);
}

#[test]
fn prepared_writes_keep_the_fonts_of_a_closed_document() {
    use vectorcraft_engine::cmd::fileio::{SaveMode, save_job, save_plan};

    for (kind, family) in [("screens", "BesidescreenA"), ("package", "Besidepack AA"), ("save", "Besidepdfsave")] {
        let (root, mut app, _) = opened(kind, &[family], &[family], true);
        assert_eq!(missing(&mut app), json!(0));
        let mut write = move |_: &str, bytes: &[u8]| {
            assert!(!bytes.is_empty());
            assert!(FontDb::global().has_family(family), "the font is available while writing {kind}");
            Ok(())
        };
        let job: Box<dyn FnOnce() + Send> = match kind {
            "screens" => {
                let export = app.session.prepare_screen_export("document.exportForScreens", &json!({"folder": root.join("screens")})).unwrap();
                Box::new(move || {
                    export.write(&mut write).unwrap();
                })
            }
            "package" => {
                let package = app.session.prepare_package(&json!({"folder": root.join("package")})).unwrap();
                Box::new(move || {
                    let reply = package.write(&mut write).unwrap();
                    assert_eq!(reply["fonts"], 1, "{reply}");
                })
            }
            _ => {
                let params = json!({"path": root.join("copy.pdf"), "options": {"thumbnails": true}});
                let plan = save_plan(&app.session, SaveMode::Copy, &params).unwrap();
                let save = save_job(&mut app.session, plan).unwrap();
                Box::new(move || {
                    save.write(write).unwrap();
                })
            }
        };

        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        assert!(app.session.documents().is_empty());
        assert!(FontDb::global().has_family(family), "{kind} still uses the font");
        std::thread::spawn(job).join().unwrap();
        assert!(!FontDb::global().has_family(family), "{kind} released the font");
    }
}

/// With the preference on, the fonts are there as the document opens.
#[test]
fn with_the_preference_on_only_fonts_that_are_not_there_are_asked_about() {
    let (_root, mut app, _) = opened("pref", &["Besidepref On"], &["Besidepref On"], true);
    assert_eq!(missing(&mut app), json!(0));
    assert!(fields(&app).is_none());
    let (_root, app, _) = opened("pref-none", &["Besidenone On"], &[], true);
    assert_eq!(fields(&app).expect("the font isn't there")["canUseForDocument"], json!(false), "looked in already");
}
