use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use craft::host::Jobs;
use craft::ui::dialog::{DialogHost, dialog_id};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::findfiles::{Rules, real_path};
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_text::FontDb;

use super::*;
use crate::dialogs::missing_fonts::KIND;
use crate::tests_folder::Folder;

fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window host").with(f)
}

/// One frame's pump of the dialogs.
fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    crate::dialogs::host::pump(app, &ctx);
}

/// The Missing Fonts dialog's fields, while it is open.
fn fields(app: &VectorcraftApp) -> Option<Value> {
    host(app, |h| h.open_dialogs().into_iter().find(|d| d.id == dialog_id(KIND)).and_then(|d| d.fields))
}

/// Set `useForDocument` to `value`.
fn ask(app: &VectorcraftApp, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().expect("a window context");
    host(app, |h| h.set_json_field(&ctx, dialog_id(KIND), "useForDocument", value))
}

/// OK on the dialog, then the frame's pump.
fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    assert!(host(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND))));
    pump(app);
}

fn with_jobs(app: &mut VectorcraftApp, jobs: Arc<dyn Jobs>) {
    app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
}

/// An app with a document open whose type is set in `families` (13-byte names), and a Fonts folder
/// next to it with the fonts of `there`. With `on`, the preference is on.
fn opened(tag: &str, families: &[&str], there: &[&str], on: bool) -> (Folder, VectorcraftApp, PathBuf) {
    let root = Folder::adopt(real_path(vectorcraft_testkit::temp_dir(&format!("beside-{tag}"))).unwrap());
    std::fs::create_dir_all(root.join("Fonts")).unwrap();
    for family in there {
        std::fs::write(root.join("Fonts").join(format!("{family}.ttf")), vectorcraft_testkit::fonts::renamed(family)).unwrap();
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.adopt_context(&crate::testing::ui_context());
    with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.session.search_rules = Some(Rules { user_content: vec![root.to_path_buf()], ..Rules::default() });
    app.session.prefs.load_document_fonts = on;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    for (i, family) in families.iter().enumerate() {
        app.run("text.create", json!({"x": 10, "y": 40 + 40 * i, "text": "Type", "font": family})).unwrap();
    }
    let doc = root.join("doc.vectorcraft");
    app.run("document.save", json!({"path": doc})).unwrap();
    app.run("file.close", json!({})).unwrap();
    open(&mut app, &doc);
    (root, app, doc)
}

fn open(app: &mut VectorcraftApp, doc: &Path) {
    crate::io::open_path(app, &doc.to_string_lossy()).unwrap();
    pump(app);
}

fn missing(app: &mut VectorcraftApp) -> Value {
    app.session.execute("text.missingFonts", &json!({})).unwrap()["count"].clone()
}

#[test]
fn use_for_this_document_uses_the_fonts_beside_it_until_it_closes() {
    let (root, mut app, doc) = opened("all", &["Besideall One"], &["Besideall One"], false);
    let f = fields(&app).expect("the font is missing");
    assert_eq!((&f["canUseForDocument"], f.get("useForDocument")), (&json!(true), None), "{f}");
    assert!(ask(&app, json!("yes")).is_err());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(app.document_fonts.is_empty(), "read");
    assert_eq!(missing(&mut app), json!(0), "{}", app.ui.status);
    assert!(app.ui.status.contains("1 font next to the document is used"), "{}", app.ui.status);
    assert!(fields(&app).is_none(), "nothing is missing: the dialog stays closed");
    assert!(!app.session.active().unwrap().is_dirty());
    assert_eq!(std::fs::read_dir(root.join("Fonts")).unwrap().count(), 1, "nothing is copied");

    app.run("file.close", json!({})).unwrap();
    open(&mut app, &doc);
    assert!(fields(&app).is_some(), "the font was released with the document");
}

#[test]
fn confirming_document_fonts_outside_the_read_roots_is_refused() {
    let (root, mut app, _) = opened("denied", &["Besideblock A"], &["Besideblock A"], false);
    let allowed = root.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    confine(Some(&roots), || ask(&app, json!(true))).unwrap();

    let ctx = app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("readable Fonts folder"), "{reply}");
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert_eq!(missing(&mut app), json!(1));

    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        crate::dialogs::host::pump(app, ui.ctx());
    });
    panel.app().run("ui.missingFontsDialog", json!({})).unwrap();
    confine(Some(&roots), || {
        ask(&panel.app(), json!(true)).unwrap();
        ask(&panel.app(), json!(false)).unwrap();
    });
    assert!(fields(&panel.app()).unwrap().get("useForDocument").is_none());
    panel.click("Use for This Document");
    assert_eq!(missing(&mut panel.app()), json!(0));
}

#[test]
fn a_refused_batch_keeps_the_requests_as_they_were() {
    let (root, app, _) = opened("batch", &["Besidebatch A"], &["Besidebatch A"], false);
    let ctx = app.ui_ctx.clone().unwrap();
    let refused = |field: &str, value: Value| {
        let fields = [(field.to_string(), value), ("chosen".to_string(), json!(true))];
        host(&app, |h| h.set_json_fields(&ctx, dialog_id(KIND), &fields)).unwrap_err()
    };
    let before = fields(&app).unwrap();
    for (field, value) in [("useForDocument", json!(true)), ("searchFolder", json!(root.to_string_lossy())), ("discard", json!(true))] {
        assert!(refused(field, value).contains("chosen"));
        assert_eq!(fields(&app).unwrap(), before, "{field}");
    }

    // An earlier request keeps the scope of the caller that made it.
    let allowed = root.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    confine(Some(&roots), || ask(&app, json!(true))).unwrap();
    refused("discard", json!(true));
    let scope = host(&app, |h| h.get::<super::super::MissingFontsDialog>().unwrap().state.beside.asked.clone()).unwrap();
    assert!(scope.run(|| vectorcraft_engine::file_access::check_read(&root.join("Fonts").to_string_lossy())).is_err());
}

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
    let ctx = app.ui_ctx.clone().unwrap();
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

/// A font that isn't there is asked about again, without the button: the folder was looked in.
#[test]
fn the_dialog_comes_back_for_the_fonts_that_are_not_beside_the_document() {
    let (root, mut app, _) = opened("some", &["Besidesome On", "Besidesome Tw"], &["Besidesome On"], false);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(app.document_fonts.is_empty(), "read");
    let f = fields(&app).expect("one font is still missing");
    assert_eq!((f["fonts"].as_array().unwrap().len(), &f["fonts"][0]["family"]), (1, &json!("Besidesome Tw")), "{f}");
    assert_eq!(f["canUseForDocument"], json!(false));
    assert!(ask(&app, json!(true)).is_err_and(|e| e.contains("wasn't looked in")));
    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], json!(true));

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);
    let other = root.join("other");
    std::fs::create_dir_all(other.join("Fonts")).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();
    let f = fields(&app).expect("one font is still missing after Save As");
    assert_eq!(f["canUseForDocument"], json!(true));
    assert!(ask(&app, json!(true)).is_ok());
    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], json!(false));
}

#[test]
fn a_new_missing_font_offers_to_search_the_same_folder_again() {
    let (before, after) = ("Besideagain A", "Besideagain B");
    let (_root, mut app, _) = opened("again", &[before], &[after], true);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], false);

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);
    app.run("text.create", json!({"x": 10, "y": 80, "text": "More type", "font": after})).unwrap();
    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();

    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], true);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], true);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert_eq!(missing(&mut app), json!(1));
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], false);
}

/// A host that keeps each job for the test to run.
#[derive(Default)]
struct Held(Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl Jobs for Held {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

impl Held {
    fn run_one(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        assert_eq!(jobs.len(), 1);
        jobs.into_iter().for_each(|job| job());
    }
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

#[test]
fn using_the_fonts_next_to_the_document_waits_for_the_folder_search() {
    let (_root, mut app, _) = opened("search-beside", &["Besidesrch AA"], &[], false);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], true);
    host(&app, |h| {
        let dialog = h.get_mut::<super::super::MissingFontsDialog>().unwrap();
        dialog.state.status.insert("state".into(), json!("searching"));
    });
    ask(&app, json!(true)).unwrap();

    let ctx = app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert!(reply["error"].as_str().unwrap().contains("a font folder search is running"), "{reply}");
    assert!(!host(&app, |h| h.confirm_by_id(&ctx, dialog_id(KIND))));
    assert_eq!(fields(&app).unwrap()["state"], "searching");
}

#[test]
fn a_font_change_restarts_the_pending_read() {
    let (before, after) = ("Besideedit AA", "Besideedit BB");
    let (_root, mut app, _) = opened("edit", &[before], &[before, after], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let st = app.session.active().unwrap();
    let uid = st.uid;
    let mut id = None;
    st.doc.walk(|n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)) {
            id = Some(n.id.0);
        }
    });
    start(&mut app, uid).unwrap();
    app.run("text.setStyle", json!({"id": id.unwrap(), "font": after})).unwrap();

    held.run_one();
    assert!(finish(&mut app).is_empty());
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(before));
    held.run_one();
    assert_eq!(finish(&mut app), [uid]);
    assert_eq!(missing(&mut app), json!(0));
}

#[test]
fn saving_in_a_different_folder_restarts_the_pending_read_there() {
    let family = "Besidesave AA";
    let (root, mut app, _) = opened("save", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let uid = app.session.active().unwrap().uid;
    start(&mut app, uid).unwrap();
    let other = root.join("other");
    let new_font = other.join("Fonts").join("New.ttf");
    std::fs::create_dir_all(other.join("Fonts")).unwrap();
    std::fs::write(&new_font, vectorcraft_testkit::fonts::renamed(family)).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    held.run_one();
    assert!(finish(&mut app).is_empty());
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    held.run_one();
    assert_eq!(finish(&mut app), [uid]);
    let r = app.run("text.documentFonts", json!({})).unwrap();
    assert_eq!(r["fonts"][0]["file"], json!(new_font), "{r}");
}

#[test]
fn saving_without_a_fonts_folder_discards_the_pending_read() {
    let family = "Besidegone AA";
    let (root, mut app, _) = opened("gone", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(fields(&app).is_none());
    let other = root.join("other");
    std::fs::create_dir(&other).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    held.run_one();
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert_eq!(app.ui.status, "There is no Fonts folder next to the document");
    assert_eq!(fields(&app).expect("the dialog comes back")["canUseForDocument"], json!(false));
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(family));
}

#[test]
fn a_document_closed_while_its_fonts_are_read_leaves_nothing_loaded() {
    let (_root, mut app, _) = opened("closed", &["Besideclose A"], &["Besideclose A"], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let uid = app.session.active().unwrap().uid;
    start(&mut app, uid).unwrap();
    assert!(finish(&mut app).is_empty() && app.document_fonts.len() == 1, "not read yet");
    app.session.execute("file.close", &json!({})).unwrap();
    assert_eq!(app.ui.status, READING);
    held.run_one();
    assert!(finish(&mut app).is_empty() && app.document_fonts.is_empty(), "no document to ask about");
    assert!(app.ui.status.is_empty());
    assert!(!FontDb::global().has_family("Besideclose A"));
    assert!(start(&mut app, uid).is_err_and(|e| e.contains("no longer open")));
}

#[test]
fn a_revert_discards_the_pending_font_read() {
    let family = "Besiderevrt A";
    let (_root, mut app, _) = opened("revert", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(fields(&app).is_none());

    // Revert is there only for a document with unsaved changes.
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.execute("file.revert", &json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.uid, uid);
    assert_ne!(st.reverts, reverts);

    held.run_one();
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert!(app.ui.status.is_empty());
    assert_eq!(fields(&app).expect("the dialog comes back")["canUseForDocument"], json!(true));
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(family));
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

/// The button is drawn only where it is offered.
#[test]
fn the_button_is_drawn_where_the_folder_was_not_looked_in() {
    for offered in [true, false] {
        let mut shown = false;
        let mut out = crate::testing::ui_context().run_ui(Default::default(), |ui| {
            let before = ui.min_rect();
            Part { offered, asked: None }.button(ui, true);
            shown = ui.min_rect() != before;
        });
        out.textures_delta.clear();
        assert_eq!(shown, offered);
    }
}

#[test]
fn the_status_tells_how_many_fonts_are_used_and_the_first_note() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    status(&mut app, &json!({"fonts": [], "notes": []}));
    assert!(app.ui.status.starts_with("No matching fonts"));
    let reply = json!({"fonts": [{}, {}], "notes": ["A Regular is drawn from b.ttf"]});
    status(&mut app, &reply);
    assert!(app.ui.status.starts_with("2 fonts next to the document"));
    assert!(app.ui.status.ends_with("; 1 note: A Regular is drawn from b.ttf"));
}

#[test]
fn the_status_keeps_every_note_for_the_hover() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let notes = ["A Regular is drawn from b.ttf", "c.ttf could not be read", "d.ttf could not be read"];
    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    status(&mut app, &json!({"fonts": [{}], "notes": notes, "warning": warning}));
    assert!(app.ui.status.starts_with(warning));
    assert!(app.ui.status.ends_with("; 3 notes: A Regular is drawn from b.ttf"));
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes.map(str::to_string).to_vec())));
}
