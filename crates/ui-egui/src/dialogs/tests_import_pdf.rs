//! The Import PDF dialog: opening and placing multi-page and password-protected PDFs.

use craft::ui::dialog::{HeldOk, StackDialog};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_testkit::ai;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf, pdf_with};

use super::import_pdf::ImportPdfDialog;
use super::*;
use crate::{VectorcraftApp, io};

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("a UI context")
}

/// The id of the open Import PDF dialog.
fn dialog_id(app: &VectorcraftApp) -> Option<craft::ui::dialog::DialogId> {
    app.dialogs()?.with(|host| host.get::<ImportPdfDialog>().map(|d| d.id()))
}

fn is_open(app: &VectorcraftApp) -> bool {
    dialog_id(app).is_some()
}

/// `ui.dialog.set` on the open dialog.
fn try_set(app: &VectorcraftApp, key: &str, v: serde_json::Value) -> Result<(), String> {
    let (ctx, id) = (ctx(app), dialog_id(app).ok_or("no Import PDF dialog")?);
    app.dialogs().ok_or("no dialog host")?.with(|host| host.set_json_field(&ctx, id, key, v))
}

fn set(app: &mut VectorcraftApp, key: &str, v: serde_json::Value) {
    try_set(app, key, v).unwrap();
}

fn field(app: &VectorcraftApp, key: &str) -> serde_json::Value {
    app.dialogs().unwrap().with(|host| host.get::<ImportPdfDialog>().unwrap().json_fields().unwrap()[key].clone())
}

/// OK as the user presses it: the dialog files it, the pump opens or places, and the dialog closes on success.
/// `Err` when the pump refused it.
fn confirm(app: &mut VectorcraftApp) -> Result<(), String> {
    let (ctx, id) = (ctx(app), dialog_id(app).ok_or("no Import PDF dialog")?);
    let dialogs = app.dialogs().ok_or("no dialog host")?;
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
    super::import_pdf::pump(app, &ctx);
    match dialogs.with(|host| host.held_state(id)) {
        Some(HeldOk::Accepted) => {
            dialogs.with(|host| host.confirm_by_id(&ctx, id));
            Ok(())
        }
        Some(HeldOk::Refused(reason)) => Err(format!("{reason:?}")),
        _ => Ok(()),
    }
}

/// Three pages, 100, 200 and 300 pt wide; the second has a 50 × 60 art box.
fn three_pages() -> Vec<u8> {
    let mut second = PdfPage::new(200.0, 200.0, "0 0 1 rg 20 20 40 40 re f");
    second.art = Some([10.0, 10.0, 60.0, 70.0]);
    pdf(&[PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), second, PdfPage::new(300.0, 100.0, "1 0 0 rg 0 0 30 30 re f")], None)
}

fn artboard_widths(app: &VectorcraftApp) -> Vec<f64> {
    app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect.width()).collect()
}

fn click_page_footer_ok(app: VectorcraftApp, dismiss: bool) -> egui_kittest::Harness<'static, VectorcraftApp> {
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
        move |ui, app: &mut VectorcraftApp| {
            if !std::mem::replace(&mut fonts, true) {
                crate::testing::install(ui.ctx());
                return;
            }
            app.dialogs().unwrap().with(|host| host.run(ui));
            super::import_pdf::pump(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    if dismiss {
        h.get_by_label("OK").focus();
        h.run_steps(2);
        h.get_by_label("OK").click_accesskit();
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        });
    } else {
        h.get_by_label("OK").click();
    }
    h.run_steps(4);
    assert!(!is_open(h.state()));
    h
}

/// The choices stand beside the page preview, and under it in a narrow window. In a short one the dialog scrolls to
/// them.
#[test]
fn the_choices_go_under_the_preview_in_a_narrow_window() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let last = "Import PDF pages as links";
    let pages = |size: egui::Vec2| {
        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.exact_window(size);
        io::open_bytes(&mut panel.app(), "three.pdf", &three_pages(), None).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        panel
    };
    let is_whole = |panel: &Panel, name: &str, role: Role| {
        let whole = panel.rect_role(name, role);
        panel.seen_rect_role(name, role).is_some_and(|seen| (seen.size() - whole.size()).length() < 1.0)
    };
    for (width, beside) in [(1200.0, true), (420.0, false)] {
        let panel = pages(egui::vec2(width, 1200.0));
        let turn = panel.rect_role("Last Page", Role::BUTTON);
        let crop = panel.rect_role("Crop To", Role::COMBO_BOX);
        assert_eq!(crop.left() >= turn.right(), beside, "a window {width} wide: {turn:?} {crop:?}");
        assert_eq!(crop.top() >= turn.bottom(), !beside, "a window {width} wide: {turn:?} {crop:?}");
        for (name, role) in [("Crop To", Role::COMBO_BOX), ("Text", Role::COMBO_BOX), (last, Role::CHECK_BOX)] {
            assert!(is_whole(&panel, name, role), "{name} in a window {width} wide");
        }
    }

    let mut panel = pages(egui::vec2(420.0, 360.0));
    assert!(!is_whole(&panel, last, Role::CHECK_BOX), "the check box is below the short window");
    panel.reveal(last);
    panel.frame();
    assert!(is_whole(&panel, last, Role::CHECK_BOX), "the dialog scrolls to the check box");
}

/// The Crop To menu names the page boxes in the interface language, by their own rows: the German "Crop" of the
/// Pathfinder panel is another word. Picking a name picks its box.
#[test]
fn the_crop_to_menu_is_in_the_interface_language() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let german = crate::i18n::tests::lang("de");
    crate::i18n::in_language(german, || {
        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.exact_window(egui::vec2(1200.0, 1200.0));
        io::open_bytes(&mut panel.app(), "three.pdf", &three_pages(), None).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        let menu = crate::i18n::tr(german, "Crop To");
        panel.click_role(menu, Role::COMBO_BOX);
        panel.frame();
        let named = |label| crate::i18n::tr_ctx_row(german, "page-box", label).unwrap_or_else(|| panic!("no German row for {label}"));
        for label in ["Bounding Box", "Art", "Crop", "Trim", "Bleed", "Media"] {
            assert!(panel.shows_role(named(label), Role::LIST_BOX_OPTION), "{label}: {:?}", panel.names());
        }
        let trim = named("Trim");
        panel.click_menu_item(trim);
        panel.frame();
        assert_eq!(panel.value_role(menu, Role::COMBO_BOX).as_deref(), Some(trim), "the closed menu shows the picked box");
        assert_eq!(field(&panel.app(), "cropTo"), json!("trim"));
    });
}

/// Two pages, the second of which can't be read, and why.
fn second_page_damaged() -> (Vec<u8>, String) {
    let bytes = pdf(&[PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), PdfPage::new(200.0, 100.0, "0 g (unfinished")], None);
    let why = fileio::page_document(&bytes, 1, &fileio::LoadOptions::default()).unwrap_err().to_string();
    (bytes, why)
}

/// A page that can't be read shows why under the choices, opening and placing, until another page is shown.
#[test]
fn a_page_that_cannot_be_read_shows_why_it_has_no_picture() {
    use crate::tests::panel_harness::Panel;

    let (bytes, why) = second_page_damaged();
    for placing in [false, true] {
        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 900.0));
        if placing {
            place(&mut panel.app(), &bytes, json!({"link": false})).unwrap();
        } else {
            io::open_bytes(&mut panel.app(), "two.pdf", &bytes, None).unwrap();
        }
        let shown = |panel: &Panel| {
            let app = panel.app();
            (field(&app, "previewed"), field(&app, "previewError"))
        };
        panel.frame();
        panel.frame();
        assert_eq!(shown(&panel), (json!(true), json!(null)), "page 1, placing: {placing}");
        assert!(panel.shows("Page preview"));

        set(&mut panel.app(), "page", json!(2));
        assert_eq!(shown(&panel), (json!(false), json!(null)), "page 2 before its preview, placing: {placing}");
        panel.take_said();
        panel.frame();
        panel.frame();
        let (previewed, reason) = shown(&panel);
        let reason = reason.as_str().expect("the preview gives a reason").to_string();
        assert_eq!(previewed, json!(true));
        assert!(reason.contains(&why), "placing: {placing}: {reason}");
        assert!(panel.take_said().contains(&reason), "the reason is announced, placing: {placing}");
        // The announcement ends, and the text stays.
        panel.advance(1.0);
        panel.frame();
        assert!(panel.shows(&reason) && !panel.shows("Page preview"), "placing: {placing}");

        set(&mut panel.app(), "page", json!(1));
        panel.frame();
        panel.advance(1.0);
        panel.frame();
        assert_eq!(shown(&panel), (json!(true), json!(null)), "page 1 again, placing: {placing}");
        assert!(!panel.shows(&reason) && panel.shows("Page preview"), "placing: {placing}");
    }
}

/// The frame in which a control turns the page no longer shows the reason of the page before.
#[test]
fn the_reason_goes_in_the_frame_that_turns_the_page() {
    use crate::tests::panel_harness::Panel;

    let (bytes, _) = second_page_damaged();
    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 900.0));
    io::open_bytes(&mut panel.app(), "two.pdf", &bytes, None).unwrap();
    set(&mut panel.app(), "page", json!(2));
    panel.frame();
    panel.frame();
    let reason = field(&panel.app(), "previewError").as_str().expect("the preview gives a reason").to_string();
    // The announcement, which has the same text, ends.
    panel.advance(1.0);
    panel.press("Previous Page");
    assert_eq!(field(&panel.app(), "page"), json!(2));
    assert!(panel.shows(&reason));
    let (pos, modifiers) = (panel.rect("Previous Page").center(), egui::Modifiers::NONE);
    panel.frame_with(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers }]);
    assert_eq!(field(&panel.app(), "page"), json!(1));
    assert!(!panel.shows(&reason));
}

#[test]
fn preview_fields_are_read_only() {
    let mut app = app();
    io::open_bytes(&mut app, "three.pdf", &three_pages(), None).unwrap();
    let previewed = field(&app, "previewed");
    let preview_error = field(&app, "previewError");
    assert!(try_set(&app, "previewed", json!(!previewed.as_bool().unwrap())).is_err());
    assert!(try_set(&app, "previewError", json!("A new reason")).is_err());
    assert_eq!(field(&app, "previewed"), previewed);
    assert_eq!(field(&app, "previewError"), preview_error);
}

/// A refused OK hides the preview's reason. The dialog announces the reason again when it returns.
#[test]
fn a_reason_a_refused_ok_replaced_is_announced_when_it_shows_again() {
    use crate::tests::panel_harness::Panel;

    let (bytes, _) = second_page_damaged();
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-preview-refused");
    let missing = dir.join("missing.pdf").to_string_lossy().into_owned();
    let mut panel = Panel::new(app_with_files(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 900.0));
    io::open_bytes(&mut panel.app(), "two.pdf", &bytes, None).unwrap();
    set(&mut panel.app(), "page", json!(2));
    panel.frame();
    panel.frame();
    let reason = field(&panel.app(), "previewError").as_str().expect("the preview gives a reason").to_string();
    let times = |said: &[String]| said.iter().filter(|text| **text == reason).count();
    assert_eq!(times(&panel.take_said()), 1);
    panel.frame();
    assert_eq!(times(&panel.take_said()), 0, "it is announced once");
    set(&mut panel.app(), "path", json!(missing));
    confirm(&mut panel.app()).expect_err("the missing file can't be opened");
    panel.frame();
    panel.advance(1.0);
    panel.frame();
    assert!(!panel.shows(&reason));
    assert_eq!(field(&panel.app(), "previewError"), json!(reason));
    panel.take_said();
    set(&mut panel.app(), "range", json!("1"));
    panel.frame();
    panel.frame();
    assert_eq!(times(&panel.take_said()), 1, "the changed range clears the refusal");
}

/// Drops every job without running it.
struct Dropping;

impl craft::host::Jobs for Dropping {
    fn spawn(&self, _name: &str, _job: Box<dyn FnOnce() + Send>) {}
}

/// Where files are read off the UI thread, the preview's job gives the reason, and so does one that never ran.
#[test]
fn a_preview_job_that_fails_or_never_runs_gives_a_reason() {
    let (bytes, why) = second_page_damaged();
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        let ctx = ctx(&app);
        let use_jobs = |app: &mut VectorcraftApp, jobs: std::sync::Arc<dyn craft::host::Jobs>| {
            let host = craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build();
            app.host = std::sync::Arc::new(host);
        };
        use_jobs(&mut app, std::sync::Arc::new(craft::host::InlineJobs));
        place(&mut app, &bytes, json!({"link": false})).unwrap();
        set(&mut app, "page", json!(2));
        super::import_pdf::pump(&mut app, &ctx);
        assert_eq!(field(&app, "previewed"), json!(false), "the job's result has not been taken yet");
        super::import_pdf::pump(&mut app, &ctx);
        let reason = field(&app, "previewError");
        assert!(reason.as_str().is_some_and(|reason| reason.contains(&why)), "{reason}");

        use_jobs(&mut app, std::sync::Arc::new(Dropping));
        set(&mut app, "page", json!(1));
        super::import_pdf::pump(&mut app, &ctx);
        super::import_pdf::pump(&mut app, &ctx);
        assert_eq!(field(&app, "previewError"), json!(crate::background::WORKER_STOPPED));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_stopped_preview_refuses_the_ok_waiting_for_it() {
    use std::sync::Arc;

    let dir = vectorcraft_testkit::TempDir::new("import-pdf-stopped-preview");
    let path = dir.join("two.pdf");
    std::fs::write(&path, import_pdf::tests::large_pdf(false, false)).unwrap();
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        app.services.open_source = Some(Box::new(|p| fileio::OpenFile::open(std::path::Path::new(p))));
        app.run("prefs.set", json!({"key": "pdfTextAs", "value": "outlines"})).unwrap();
        app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(Arc::new(Dropping)).build());
        crate::place::run_for_user(&mut app, &json!({"path": path.to_string_lossy(), "link": false})).unwrap();
        let (ctx, id) = (ctx(&app), dialog_id(&app).unwrap());
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        import_pdf::pump(&mut app, &ctx);
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Waiting));
        import_pdf::pump(&mut app, &ctx);
        let reason = crate::background::WORKER_STOPPED;
        assert_eq!(field(&app, "previewError"), json!(reason));
        import_pdf::pump(&mut app, &ctx);
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(craft::ui::runtime::env::Label::from(reason.to_string()))));
        assert!(app.placing.pending.is_empty());

        app.host =
            Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(Arc::new(craft::host::InlineJobs)).build());
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        import_pdf::pump(&mut app, &ctx);
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Waiting));
        import_pdf::pump(&mut app, &ctx);
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Accepted));
    });
}

#[test]
fn pdf_page_footer_ok_opens_the_chosen_range() {
    let mut app = app();
    io::open_bytes(&mut app, "three.pdf", &three_pages(), None).unwrap();
    set(&mut app, "allPages", json!(false));
    set(&mut app, "range", json!("2-3"));

    let h = click_page_footer_ok(app, false);
    assert_eq!(artboard_widths(h.state()), [200.0, 300.0]);
}

#[test]
fn confirming_a_desktop_pdf_import_queues_the_read_and_closes_the_dialog() {
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        io::open_bytes(&mut app, "three.pdf", &three_pages(), Some("three.pdf".into())).unwrap();
        set(&mut app, "allPages", json!(false));
        set(&mut app, "range", json!("2-3"));
        confirm(&mut app).unwrap();
        assert!(!is_open(&app));
        assert_eq!(app.opening.pending.len(), 1);
        assert_eq!(app.opening.pending[0].path, "three.pdf");
        assert!(crate::opening::any_shown(&app));
    });
}

/// On the web with `hostSaveInPlace` on, a PDF the page sent that waits for its pages, while a file
/// of the same name opens and takes that name, opens untitled once confirmed.
#[test]
fn a_page_pdf_confirmed_after_its_name_was_taken_opens_untitled() {
    let mut app = app();
    let page = crate::services::Inbox::default();
    app.services.page_inbox = Some(page.clone());
    app.services.download = Some(Box::new(|_: &str, _: &[u8]| Ok(())));
    app.run("prefs.set", json!({"key": "hostSaveInPlace", "value": true})).unwrap();
    let documents = app.session.documents().len();
    page.lock().unwrap().push(("one/three.pdf".into(), three_pages()));
    app.drain_inbox();
    assert_eq!(field(&app, "path"), "three.pdf", "the waiting import has the name");
    page.lock().unwrap().push(("two/three.pdf".into(), pdf(&[PdfPage::new(80.0, 40.0, "")], None)));
    app.drain_inbox();
    assert_eq!(app.session.documents().len(), documents + 1);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("three.pdf"), "the one-page file opens at once");
    confirm(&mut app).unwrap();
    assert_eq!(app.session.documents().len(), documents + 2);
    assert_eq!(app.session.active().unwrap().path, None, "the confirmed import opens untitled");
    assert_eq!(app.session.documents().iter().filter(|st| st.path.as_deref() == Some("three.pdf")).count(), 1);
}

#[test]
fn files_picked_together_keep_background_visibility_through_pdf_confirmation() {
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        let drawing = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
        let pdf = three_pages();
        app.services.read = Some(Box::new(move |path: &str| Ok(if path.ends_with(".pdf") { pdf.clone() } else { drawing.clone() })));
        crate::opening::queue(&mut app, ["/art/first.vectorcraft", "/art/three.pdf"].map(|name| (name.to_string(), None)));
        assert!(crate::opening::any_shown(&app));
        assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 2);
        crate::opening::tests::open_ready(&mut app);
        assert!(is_open(&app), "the PDF options still ask for pages");
        assert!(app.opening.pending.is_empty());

        confirm(&mut app).unwrap();
        assert_eq!(app.opening.pending.len(), 1);
        assert!(!crate::opening::any_shown(&app), "the PDF read stays in the background");
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(artboard_widths(&app), [100.0, 200.0, 300.0]);
    });
}

#[test]
fn opening_a_multi_page_pdf_asks_for_the_pages() {
    let mut app = app();
    io::open_bytes(&mut app, "three.pdf", &three_pages(), Some("/tmp/three.pdf".into())).unwrap();
    assert_eq!(app.session.documents().len(), 1, "nothing opened yet");
    assert_eq!((field(&app, "mode"), field(&app, "pageCount")), (json!("open"), json!(3)));
    assert_eq!(field(&app, "cropTo"), "crop");
    // Page navigation stays within the file.
    set(&mut app, "page", json!(9));
    assert_eq!(field(&app, "page"), 3);
    // A bad range is refused where it is read: nothing opens and the dialog stays.
    set(&mut app, "allPages", json!(false));
    assert!(try_set(&app, "range", json!("2-7")).is_err());
    assert_eq!(app.session.documents().len(), 1);
    assert!(is_open(&app));
    set(&mut app, "range", json!("2-3"));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app), "the dialog and the file it held are let go");
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(artboard_widths(&app), [200.0, 300.0]);
    assert_eq!(app.views.len(), 2, "views follow the documents");
}

#[test]
fn all_pages_and_a_crop_box() {
    let mut app = app();
    io::open_bytes(&mut app, "three.pdf", &three_pages(), None).unwrap();
    set(&mut app, "cropTo", json!("bounding"));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [10.0, 40.0, 30.0]);
}

/// Each layer's objects in the active document: placed documents (true) or not.
fn placed_pages(app: &VectorcraftApp) -> Vec<bool> {
    let doc = &app.session.active().unwrap().doc;
    doc.layers.iter().flat_map(|l| l.children().cloned().unwrap_or_default()).map(|n| matches!(n.kind, NodeKind::PlacedDocument(_))).collect()
}

/// OK opens a shared file from the buffer the dialog holds: the linked pages keep that buffer, not a
/// copy of it.
#[test]
fn linked_pages_keep_the_buffer_the_dialog_was_given() {
    use std::sync::Arc;
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-shared-buffer");
    let path = dir.join("three.pdf").to_string_lossy().into_owned();
    let bytes = fileio::share_file(three_pages());
    std::fs::write(&path, bytes.as_slice()).unwrap();
    let mut app = app();
    io::open_bytes(&mut app, &path, &bytes, Some(path.clone())).unwrap();
    confirm(&mut app).unwrap();
    assert_eq!(placed_pages(&app), [true, true, true]);
    let images = &app.session.doc().unwrap().doc.images;
    assert!(images.values().any(|blob| Arc::ptr_eq(&blob.bytes, &bytes)));
}

#[test]
fn import_pdf_pages_as_links_opens_each_page_linked() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-link-pages");
    let path = dir.join("three.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, three_pages()).unwrap();
    let mut app = app();
    // All pages: checked without a click.
    io::open_bytes(&mut app, &path, &three_pages(), Some(path.clone())).unwrap();
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(artboard_widths(&app), [100.0, 200.0, 300.0]);
    assert_eq!(placed_pages(&app), [true, true, true], "All opens the pages linked");
    // A range: cleared, and checked by hand it opens the range linked.
    io::open_bytes(&mut app, &path, &three_pages(), Some(path.clone())).unwrap();
    set(&mut app, "allPages", json!(false));
    set(&mut app, "range", json!("1, 3"));
    assert_eq!(field(&app, "linksOn"), false, "Range: cleared");
    set(&mut app, "linkPages", json!(true));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(artboard_widths(&app), [100.0, 300.0]);
    assert_eq!(placed_pages(&app), [true, true]);
    // A file given without its path, or opened with a password, can't link its pages: they open as art.
    io::open_bytes(&mut app, "three.pdf", &three_pages(), None).unwrap();
    set(&mut app, "linkPages", json!(true));
    confirm(&mut app).unwrap();
    assert_eq!(placed_pages(&app), [false, false, false]);
    let two = pdf(&[PdfPage::new(10.0, 10.0, "0 g 0 0 5 5 re f"), PdfPage::new(20.0, 10.0, "0 g 0 0 5 5 re f")], Some("pw"));
    let locked = dir.join("two.pdf").to_string_lossy().into_owned();
    std::fs::write(&locked, &two).unwrap();
    io::open_bytes(&mut app, &locked, &two, Some(locked.clone())).unwrap();
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    set(&mut app, "linkPages", json!(true));
    confirm(&mut app).unwrap();
    assert_eq!(placed_pages(&app), [false, false]);
}

/// Picking All checks Import PDF pages as links and picking Range clears it. A click on the box
/// stands until the other one is picked; picking the one already picked or editing the range keeps
/// it. `ui.dialog.set` picks the way the buttons do.
#[test]
fn picking_all_or_a_range_sets_the_links_default() {
    let mut app = app();
    io::open_bytes(&mut app, "three.pdf", &three_pages(), Some("/tmp/three.pdf".into())).unwrap();
    let on = |app: &VectorcraftApp| field(app, "linksOn") == json!(true);
    assert!(on(&app), "All: checked");
    set(&mut app, "allPages", json!(false));
    assert!(!on(&app), "Range: cleared");
    set(&mut app, "linkPages", json!(true));
    set(&mut app, "allPages", json!(false));
    set(&mut app, "range", json!("1-2"));
    assert!(on(&app), "checked by hand, picking Range again and editing the range keep it");
    set(&mut app, "allPages", json!(true));
    assert!(on(&app), "All: checked");
    set(&mut app, "linkPages", json!(false));
    set(&mut app, "allPages", json!(true));
    assert!(!on(&app), "cleared by hand, picking All again keeps it");
    set(&mut app, "allPages", json!(false));
    set(&mut app, "allPages", json!(true));
    assert!(on(&app), "All picked after Range: checked again");
    assert_eq!(field(&app, "__linkable"), true);
    assert!(try_set(&app, "__linkable", json!(false)).is_err(), "the facts about the file are not editable");
    // A file given without its path can't link its pages: the box stays clear.
    let (ctx, id) = (ctx(&app), dialog_id(&app).unwrap());
    app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
    io::open_bytes(&mut app, "three.pdf", &three_pages(), None).unwrap();
    assert!(!on(&app));
}

/// On the web a PDF's pages don't open linked even with a file name, since the browser can't read
/// the file again: All Pages leaves Import PDF Pages as Links clear.
#[test]
fn a_pdf_opened_on_the_web_does_not_link_its_pages() {
    let services = crate::Services { download: Some(Box::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    io::open_bytes(&mut app, "three.pdf", &three_pages(), Some("three.pdf".into())).unwrap();
    assert!(is_open(&app));
    assert_eq!((field(&app, "__linkable"), field(&app, "linksOn")), (json!(false), json!(false)));
}

#[test]
fn single_page_pdfs_open_directly() {
    let mut app = app();
    io::open_bytes(&mut app, "one.pdf", &pdf(&[PdfPage::new(80.0, 40.0, "")], None), None).unwrap();
    assert!(!is_open(&app));
    assert_eq!(artboard_widths(&app), [80.0]);
}

#[test]
fn a_password_protected_pdf_asks_for_its_password() {
    let mut app = app();
    let bytes = pdf(&[PdfPage::new(120.0, 60.0, "1 0 0 rg 0 0 20 20 re f")], Some("pw"));
    io::open_bytes(&mut app, "locked.pdf", &bytes, None).unwrap();
    assert_eq!(field(&app, "__locked"), true);
    set(&mut app, "password", json!("nope"));
    let refusal = confirm(&mut app).unwrap_err();
    assert!(refusal.contains("password is wrong"), "{refusal}");
    assert_eq!(field(&app, "__locked"), true, "a wrong password leaves it locked");
    assert!(is_open(&app));
    assert_eq!(app.session.documents().len(), 1, "nothing opened");
    set(&mut app, "password", json!("pw"));
    // One page: unlocking opens it.
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(artboard_widths(&app), [120.0]);
    // Several pages: unlocking shows the pages first.
    let two = pdf(&[PdfPage::new(10.0, 10.0, ""), PdfPage::new(20.0, 10.0, "")], Some("pw"));
    io::open_bytes(&mut app, "two.pdf", &two, None).unwrap();
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(false), json!(2)));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [10.0, 20.0]);
}

/// The placed object: its kind (clip group or not) and bounds.
fn placed(app: &VectorcraftApp) -> (bool, craft_geom::Rect) {
    let st = app.session.active().unwrap();
    let n = st.doc.node(st.selection.objects[0]).unwrap();
    let NodeKind::Group { clip, .. } = n.kind else { panic!("{:?}", n.kind) };
    (clip, n.geometric_bounds().unwrap())
}

fn place(app: &mut VectorcraftApp, bytes: &[u8], extra: serde_json::Value) -> Result<serde_json::Value, String> {
    let mut p = json!({"name": "three.pdf", "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(o), serde_json::Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    crate::place::run(app, &p)
}

#[test]
fn pdf_page_footer_ok_places_the_chosen_page_unless_dismissed() {
    for dismiss in [false, true] {
        let mut app = app();
        place(&mut app, &three_pages(), json!({"at": [100, 120], "link": false})).unwrap();
        set(&mut app, "page", json!(2));
        set(&mut app, "cropTo", json!("art"));

        let h = click_page_footer_ok(app, dismiss);
        if dismiss {
            assert!(h.state().session.active().unwrap().selection.objects.is_empty());
        } else {
            let (_, bounds) = placed(h.state());
            assert_eq!((bounds.width(), bounds.height()), (50.0, 60.0));
        }
    }
}

#[test]
fn placing_a_pdf_page_asks_for_the_page_and_crop_box() {
    let mut app = app();
    let bytes = three_pages();
    place(&mut app, &bytes, json!({"at": [100, 120], "link": false})).unwrap();
    assert_eq!((field(&app, "mode"), field(&app, "cropTo")), (json!("place"), json!("crop")));
    assert_eq!(field(&app, "__place"), json!({"at": [100, 120], "link": false}), "the other place params wait in the dialog");
    set(&mut app, "page", json!(2));
    set(&mut app, "cropTo", json!("art"));
    let clipboard = app.session.clipboard.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    let (clip, b) = placed(&app);
    assert!(clip, "clipped to the art box");
    assert_eq!((b.width(), b.height()), (50.0, 60.0));
    assert_eq!(b.center(), craft_geom::Point::new(100.0, 120.0), "where `at` asked");
    assert_eq!(app.session.clipboard, clipboard, "the clipboard is untouched");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // With a page, no dialog; Bounding Box places the art itself.
    place(&mut app, &bytes, json!({"page": 3, "crop": "bounding"})).unwrap();
    assert!(!is_open(&app));
    let (clip, b) = placed(&app);
    assert!(!clip);
    assert_eq!((b.width(), b.height()), (30.0, 30.0));
    assert!(place(&mut app, &bytes, json!({"page": 4})).is_err());
    // A one-page PDF places right away.
    place(&mut app, &pdf(&[PdfPage::new(80.0, 40.0, "0 g 0 0 10 10 re f")], None), json!({})).unwrap();
    assert!(!is_open(&app));
    assert_eq!(placed(&app).1.width(), 80.0);
}

/// The dialog of a place starts with the crop box given as `crop` or as `cropTo`, which wins over `crop`, and OK places with
/// it. Without one, it starts with the crop box of the page.
#[test]
fn the_place_dialog_starts_with_the_crop_box_given() {
    for (given, shown, size) in [
        (json!({"crop": "art"}), "art", (true, 50.0, 60.0)),
        (json!({"cropTo": "bounding"}), "bounding", (false, 40.0, 40.0)),
        (json!({"cropTo": "art", "crop": "bounding"}), "art", (true, 50.0, 60.0)),
        (json!({}), "crop", (true, 200.0, 200.0)),
    ] {
        let mut app = app();
        let mut params = given.clone();
        params["link"] = json!(false);
        place(&mut app, &three_pages(), params).unwrap();
        assert_eq!(field(&app, "cropTo"), json!(shown), "{given}");
        set(&mut app, "page", json!(2));
        confirm(&mut app).unwrap();
        let (clip, b) = placed(&app);
        assert_eq!((clip, b.width(), b.height()), size, "{given}");
    }
}

/// A crop box or an `editingData` that `file.place` does not take is an error that names the parameter, and no dialog opens
/// for the file, also when the dialog would ask only for the password.
#[test]
fn a_place_with_a_wrong_crop_box_or_editing_data_opens_no_dialog() {
    let locked = pdf(&[PdfPage::new(120.0, 60.0, "1 0 0 rg 0 0 20 20 re f")], Some("pw"));
    for (bytes, ask) in [(three_pages(), true), (locked, false)] {
        for (given, named) in [
            (json!({"crop": "box"}), "cropTo"),
            (json!({"cropTo": "box"}), "cropTo"),
            (json!({"cropTo": 5}), "cropTo"),
            (json!({"cropTo": null}), "`cropTo` must be a string"),
            (json!({"cropTo": null, "crop": "bounding"}), "`cropTo` must be a string"),
            (json!({"cropTo": "art", "crop": null}), "`crop` must be a string"),
            (json!({"editingData": "never"}), "editingData"),
            (json!({"embeddedFonts": "no"}), "embeddedFonts"),
        ] {
            let mut app = app();
            let mut params = given.clone();
            params["showImportOptions"] = json!(ask);
            let error = place(&mut app, &bytes, params).unwrap_err();
            assert!(error.contains(named), "{given}, ask: {ask}: {error}");
            assert!(!is_open(&app), "{given}, ask: {ask}");
        }
    }
}

/// A crop box given as `crop` or as `cropTo` stands when the dialog asks only for the password. The full dialog places with
/// the box that the user chooses in it.
#[test]
fn a_place_keeps_a_given_crop_box_only_when_the_dialog_does_not_ask_for_one() {
    for key in ["crop", "cropTo"] {
        let mut app = app();
        let locked = pdf(&[PdfPage::new(120.0, 60.0, "1 0 0 rg 0 0 20 20 re f")], Some("pw"));
        place(&mut app, &locked, json!({key: "bounding", "showImportOptions": false})).unwrap();
        assert_eq!(field(&app, "__passwordOnly"), json!(true), "{key}");
        set(&mut app, "password", json!("pw"));
        confirm(&mut app).unwrap();
        let (clip, b) = placed(&app);
        assert_eq!((clip, b.width(), b.height()), (false, 20.0, 20.0), "{key}: the art's bounds");

        place(&mut app, &three_pages(), json!({key: "bounding", "link": false})).unwrap();
        set(&mut app, "page", json!(2));
        set(&mut app, "cropTo", json!("art"));
        confirm(&mut app).unwrap();
        let (clip, b) = placed(&app);
        assert_eq!((clip, b.width(), b.height()), (true, 50.0, 60.0), "{key}: the art box that was chosen");
    }
}

/// Two pages, the second `width` pt wide.
fn pages_to_width(width: f64) -> Vec<u8> {
    pdf(&[PdfPage::new(100.0, 100.0, ""), PdfPage::new(width, 100.0, "0 g 0 0 10 10 re f")], None)
}

/// Writes `bytes` to `path` with a modification time `seconds` after the Unix epoch.
fn write_dated(path: &str, bytes: &[u8], seconds: u64) {
    std::fs::write(path, bytes).unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// [`app`] reading files from disk.
fn app_with_files() -> VectorcraftApp {
    let mut app = app();
    app.services.read = Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string())));
    app
}

/// The width of the object placed last, once the files being placed are read.
fn placed_width(app: &mut VectorcraftApp) -> f64 {
    while !app.placing.pending.is_empty() {
        crate::placing::wait(app);
        crate::placing::poll(app);
    }
    let st = app.session.active().unwrap();
    st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().width().round()
}

/// The status of each linked file of the active document.
fn link_statuses(app: &mut VectorcraftApp) -> Vec<String> {
    let links = app.run("links.check", json!({})).unwrap();
    links["links"].as_array().unwrap().iter().map(|row| row["status"].as_str().unwrap().to_string()).collect()
}

/// OK places the page the dialog showed, read at once or off the UI thread, also when another program
/// has replaced the file by one of the same size. A linked page then counts as modified.
#[test]
fn ok_places_the_page_the_dialog_showed_when_its_file_was_replaced() {
    let (shown, later) = (pages_to_width(200.0), pages_to_width(700.0));
    assert_eq!(shown.len(), later.len(), "only the time and the content differ");
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-replaced");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    for (link, off_the_ui_thread) in [(true, false), (false, false), (true, true)] {
        write_dated(&path, &shown, 1_700_000_000);
        let mut app = app_with_files();
        app.placing.off_the_ui_thread = off_the_ui_thread;
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": link})).unwrap();
        set(&mut app, "page", json!(2));
        write_dated(&path, &later, 1_700_000_100);
        confirm(&mut app).unwrap();
        assert_eq!(placed_width(&mut app), 200.0, "link {link}, off the UI thread {off_the_ui_thread}");
        assert_eq!(link_statuses(&mut app), if link { vec!["modified"] } else { vec![] });
        // Placed again, the file as it is on disk now is read.
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": link, "page": 2})).unwrap();
        assert_eq!(placed_width(&mut app), 700.0);
    }
}

/// OK reuses the dialog's bytes when the original path is restored.
#[test]
fn ok_places_the_file_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-path-set");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    std::fs::write(&other, pages_to_width(700.0)).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": true})).unwrap();
    set(&mut app, "page", json!(2));
    set(&mut app, "path", json!(other));
    confirm(&mut app).unwrap();
    assert_eq!(placed_width(&mut app), 700.0);

    crate::place::run_for_user(&mut app, &json!({"path": read, "link": true})).unwrap();
    set(&mut app, "page", json!(2));
    set(&mut app, "path", json!(other));
    std::fs::write(&read, pages_to_width(400.0)).unwrap();
    set(&mut app, "path", json!(read));
    confirm(&mut app).unwrap();
    assert_eq!(placed_width(&mut app), 200.0);
}

/// A place whose `path` was changed takes the text default of the file placed, not the one shown for the file
/// the dialog read. A choice set in the dialog stays, also when it is the one shown.
#[test]
fn a_place_takes_the_text_default_of_the_file_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-other-text");
    let [plain, other, ai] = ["plain.pdf", "other.pdf", "art.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    for path in [&plain, &other, &ai] {
        std::fs::write(path, text_pages(2)).unwrap();
    }
    for (read, set_to, shown, picked, type_left) in [
        (&plain, &ai, "outlines", None, 1),
        (&ai, &plain, "text", None, 0),
        (&plain, &other, "outlines", Some("text"), 1),
        (&ai, &other, "text", Some("outlines"), 0),
        (&ai, &other, "text", Some("text"), 1),
    ] {
        let case = format!("{read} to {set_to}, picked {picked:?}");
        let mut app = app_with_files();
        set_pdf_text(&mut app, "outlines");
        crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
        assert_eq!(field(&app, "textAs"), shown, "{case}");
        if let Some(choice) = picked {
            set(&mut app, "textAs", json!(choice));
        }
        set(&mut app, "path", json!(set_to));
        confirm(&mut app).unwrap();
        opened(&mut app);
        assert_eq!(type_objects(&app), type_left, "{case}");
    }
}

/// A page placed linked through the dialog keeps the time of a file that did not change, so the file
/// is not read again to tell.
#[test]
fn a_page_placed_linked_through_the_dialog_keeps_its_files_time() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-link-time");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    write_dated(&path, &pages_to_width(200.0), 1_700_000_000);
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": path, "link": true})).unwrap();
    confirm(&mut app).unwrap();
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    let NodeKind::PlacedDocument(page) = &placed.kind else { panic!("{:?}", placed.kind) };
    assert_eq!(page.link.modified, Some(1_700_000_000_000));
}

/// A file replaced by an encrypted one while the dialog is open doesn't ask for a password: OK places
/// the page the dialog showed.
#[test]
fn ok_asks_no_password_of_a_file_that_replaced_the_one_shown() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-replaced-locked");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, pages_to_width(200.0)).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": path, "link": true})).unwrap();
    set(&mut app, "page", json!(2));
    std::fs::write(&path, pdf(&[PdfPage::new(700.0, 100.0, "")], Some("pw"))).unwrap();
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(placed_width(&mut app), 200.0);
}

/// OK given by a caller confined to a read root places a file inside it, through a dialog that asks for the
/// page and through one that asks only for the password.
#[test]
fn a_confined_ok_places_a_file_inside_the_read_root() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-confined");
    let roots = AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    let pages = [PdfPage::new(200.0, 100.0, "0 g 0 0 10 10 re f"), PdfPage::new(300.0, 100.0, "")];
    for (password, asks) in [(None, true), (Some("pw"), false)] {
        std::fs::write(&path, pdf(&pages, password)).unwrap();
        let mut app = app_with_files();
        app.services.open_reader = Some(Box::new(crate::testing::open_file));
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": false, "showImportOptions": asks})).unwrap();
        assert_eq!(field(&app, "__locked"), json!(password.is_some()));
        if let Some(password) = password {
            set(&mut app, "password", json!(password));
        }
        confine(roots.as_ref(), || confirm(&mut app)).unwrap();
        assert!(!is_open(&app), "password {password:?}");
        assert_eq!(placed_width(&mut app), 200.0, "password {password:?}");
    }
}

/// Pages opened linked from a file replaced by one of the same size while the dialog was open show the
/// pages it read, and count as modified.
#[test]
fn pages_opened_linked_count_as_modified_when_their_file_was_replaced() {
    let (shown, later) = (pages_to_width(200.0), pages_to_width(700.0));
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-replaced");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    let open = |background: bool| {
        write_dated(&path, &shown, 1_700_000_000);
        let mut app = app_with_files();
        io::open_file(&mut app, &path, background).unwrap();
        write_dated(&path, &later, 1_700_000_100);
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(artboard_widths(&app), [100.0, 200.0], "background {background}");
        assert_eq!(link_statuses(&mut app), ["modified", "modified"], "background {background}");
    };
    open(false);
    crate::opening::tests::with_threads(|| open(true));
}

/// The dialog's `path` set to another file opens that file; set back, OK opens what the dialog read.
#[test]
fn ok_opens_the_file_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-set");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&other, pages_to_width(700.0)).unwrap();
    let open = |background: bool, back: bool| {
        std::fs::write(&read, pages_to_width(200.0)).unwrap();
        let mut app = app_with_files();
        io::open_file(&mut app, &read, background).unwrap();
        set(&mut app, "path", json!(other));
        if back {
            std::fs::write(&read, pages_to_width(400.0)).unwrap();
            set(&mut app, "path", json!(read));
        }
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        let (width, title) = if back { (200.0, "read") } else { (700.0, "other") };
        assert_eq!(artboard_widths(&app), [100.0, width], "background {background}");
        let opened = app.session.active().unwrap().title();
        assert!(opened.starts_with(title), "background {background}: {opened}");
    };
    for back in [false, true] {
        open(false, back);
        crate::opening::tests::with_threads(|| open(true, back));
    }
}

#[test]
fn ok_refuses_a_truncated_replacement_pdf() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-truncated");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let truncated = b"%PDF-1.7\n";
    std::fs::write(&other, truncated).unwrap();
    let error = vectorcraft_pdf::open_pdf(truncated, None).err().unwrap().to_string();
    let open = |background: bool| {
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_file(&mut app, &read, background).unwrap();
        let dialog = dialog_id(&app).unwrap();
        set(&mut app, "path", json!(other));
        let refusal = confirm(&mut app).unwrap_err();
        assert!(refusal.contains(error.as_str()), "{refusal}");
        assert_eq!(dialog_id(&app), Some(dialog));
        assert_eq!(app.session.documents().len(), documents);
        assert!(app.opening.pending.is_empty());
    };
    open(false);
    crate::opening::tests::with_threads(|| open(true));
}

#[test]
fn ok_refuses_a_range_outside_the_replacement_pdf() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-range");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let saved = app().run("document.save", json!({"format": "pdf", "preserveEditing": true})).unwrap();
    let with_editing = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    assert!(vectorcraft_pdf::open_pdf(&with_editing, None).unwrap().editing().is_some());
    let open = |background: bool| {
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_file(&mut app, &read, background).unwrap();
        let dialog = dialog_id(&app).unwrap();
        set(&mut app, "allPages", json!(false));
        set(&mut app, "range", json!("2"));
        set(&mut app, "path", json!(other));
        let refusal = confirm(&mut app).unwrap_err();
        assert!(refusal.contains("page 2 is out of range (1\u{2013}1)"), "{refusal}");
        assert_eq!(dialog_id(&app), Some(dialog));
        assert_eq!(app.session.documents().len(), documents);
        assert!(app.opening.pending.is_empty());
    };
    for bytes in [pdf(&[PdfPage::new(100.0, 100.0, "")], None), with_editing] {
        std::fs::write(&other, bytes).unwrap();
        open(false);
        crate::opening::tests::with_threads(|| open(true));
    }
}

/// The replacement carries its VectorCraft document. A range, or Crop Box picked by hand, opens its pages,
/// linked when asked for; every page on the box Crop To starts on opens the document.
#[test]
fn ok_links_the_pages_picked_of_a_replacement_pdf_saved_with_preserve_editing() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-link-range");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    // Its editing data starts Crop To on Trim Box, so Crop Box can be picked.
    std::fs::write(&read, two_pages(true, None)).unwrap();
    let saved = app().run("document.save", json!({"format": "pdf", "preserveEditing": true})).unwrap();
    std::fs::write(&other, vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let open = |background: bool, picks: &[(&str, serde_json::Value)], linked: bool| {
        let mut app = app_with_files();
        io::open_file(&mut app, &read, background).unwrap();
        assert_eq!(field(&app, "cropTo"), "trim");
        for (key, value) in picks {
            set(&mut app, key, value.clone());
        }
        set(&mut app, "linkPages", json!(true));
        set(&mut app, "path", json!(other));
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(app.session.documents().len(), 2, "background {background}: {picks:?}");
        assert_eq!(placed_pages(&app).contains(&true), linked, "background {background}: {picks:?}");
    };
    let range = vec![("allPages", json!(false)), ("range", json!("1"))];
    let crop_box = vec![("cropTo", json!("crop"))];
    for (picks, linked) in [(&range, true), (&crop_box, true), (&vec![], false)] {
        open(false, picks, linked);
        crate::opening::tests::with_threads(|| open(true, picks, linked));
    }
}

/// `document.open` refuses to link the pages of a `.ai` saved without PDF compatibility. OK leaves the links
/// out for a range of one, and the file opens.
#[test]
fn ok_links_no_page_of_an_ai_saved_without_pdf_compatibility() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-ai-range");
    let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let mut app = app_with_files();
    let saved = app.run("document.save", json!({"format": "ai", "pdfCompatible": false})).unwrap();
    std::fs::write(&other, vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    io::open_path(&mut app, &read).unwrap();
    set(&mut app, "allPages", json!(false));
    set(&mut app, "range", json!("1"));
    set(&mut app, "linkPages", json!(true));
    set(&mut app, "path", json!(other));
    confirm(&mut app).unwrap();
    assert_eq!(app.session.documents().len(), 2);
    assert!(!placed_pages(&app).contains(&true));
}

/// A replacement whose PDF part can't be read opens from its editing data. With pages picked, or without
/// editing data that reads, OK refuses it and the dialog stays.
#[test]
fn ok_opens_a_replacement_with_a_damaged_pdf_part_only_from_its_editing_data() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-damaged");
    let read = dir.join("read.pdf").to_string_lossy().into_owned();
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(10.0, 10.0, 30.0, 30.0));
    let readable = ai::editing_data(200.0, 100.0, &ai::layer("Editing data", &art)).into_bytes();
    let unreadable = b"%AI12_CompressedData not zlib".to_vec();
    let refused_content = "/DecodeParms << /Predictor 12 /Columns 0 >>";
    let open = |background: bool, other: &str, range: bool, opens: bool| {
        let case = format!("{other}: background {background}, range {range}");
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_file(&mut app, &read, background).unwrap();
        let dialog = dialog_id(&app);
        if range {
            set(&mut app, "allPages", json!(false));
            set(&mut app, "range", json!("1"));
        }
        set(&mut app, "path", json!(other));
        if opens {
            confirm(&mut app).unwrap();
            crate::opening::tests::open_ready(&mut app);
            assert_eq!(app.session.documents().len(), documents + 1, "{case}");
            let layers = &app.session.active().unwrap().doc.layers;
            assert!(layers.iter().any(|l| l.name.as_deref() == Some("Editing data")), "{case}");
        } else {
            let refusal = confirm(&mut app).unwrap_err();
            assert!(refusal.contains("decode parameters that can't be applied"), "{case}: {refusal}");
            assert_eq!(dialog_id(&app), dialog, "{case}");
            assert_eq!(app.session.documents().len(), documents, "{case}");
            assert!(app.opening.pending.is_empty(), "{case}");
        }
    };
    for (name, private, range, opens) in
        [("whole.ai", &readable, false, true), ("range.ai", &readable, true, false), ("unreadable.ai", &unreadable, false, false)]
    {
        let other = dir.join(name).to_string_lossy().into_owned();
        std::fs::write(&other, ai::ai_with_content(private, "0 g 0 0 10 10 re f", refused_content)).unwrap();
        open(false, &other, range, opens);
        crate::opening::tests::with_threads(|| open(true, &other, range, opens));
    }
    let other = dir.join("whole.pdf").to_string_lossy().into_owned();
    std::fs::write(&other, ai::pdf_with_content(&readable, "0 g 0 0 10 10 re f", refused_content)).unwrap();
    open(false, &other, false, true);
}

/// The page of a `.ai` saved without PDF compatibility is only a notice. Without editing data that reads,
/// OK refuses the file and the dialog stays. A page of art without editing data that reads still opens.
#[test]
fn ok_opens_a_replacement_with_a_placeholder_page_only_from_its_editing_data() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-placeholder");
    let read = dir.join("read.pdf").to_string_lossy().into_owned();
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(10.0, 10.0, 30.0, 30.0));
    let readable = ai::editing_data(200.0, 100.0, &ai::layer("Editing data", &art)).into_bytes();
    let unreadable = b"%AI12_CompressedData not zlib".to_vec();
    // This data decodes, and its layer has no end.
    let layer = ai::layer("Editing data", &art);
    let cut_off = ai::editing_data(200.0, 100.0, layer.split("LB\n").next().unwrap()).into_bytes();
    let notice = "BT /F1 12 Tf 10 50 Td (Saved without its pages) Tj ET";
    let open = |background: bool, other: &str, opens: bool| {
        let case = format!("{other}: background {background}");
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_file(&mut app, &read, background).unwrap();
        let dialog = dialog_id(&app);
        set(&mut app, "path", json!(other));
        if opens {
            confirm(&mut app).unwrap();
            crate::opening::tests::open_ready(&mut app);
            assert_eq!(app.session.documents().len(), documents + 1, "{case}");
        } else {
            let refusal = confirm(&mut app).unwrap_err();
            assert!(refusal.contains("its editing data can't be read"), "{case}: {refusal}");
            assert_eq!(dialog_id(&app), dialog, "{case}");
            assert_eq!(app.session.documents().len(), documents, "{case}");
            assert!(app.opening.pending.is_empty(), "{case}");
        }
    };
    for (name, private, page, opens) in [
        ("readable.ai", &readable, notice, true),
        ("unreadable.ai", &unreadable, notice, false),
        ("cut-off.ai", &cut_off, notice, false),
        ("art.ai", &unreadable, "0 g 0 0 10 10 re f", true),
    ] {
        let other = dir.join(name).to_string_lossy().into_owned();
        std::fs::write(&other, ai::ai(private, page)).unwrap();
        open(false, &other, opens);
        crate::opening::tests::with_threads(|| open(true, &other, opens));
    }
}

/// Only the pages picked tell whether a `.ai` has art to open: a notice is refused although the page after
/// it states a box for its art, and that page opens linked. Picked together, the two open without links, since a
/// notice can't be linked.
#[test]
fn ok_refuses_a_range_of_a_replacements_placeholder_page() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-placeholder-range");
    let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let entries = "/PieceInfo << /Editor << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let notice = PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: entries.into(),
        ..PdfPage::new(100.0, 100.0, "BT /F1 12 Tf 10 50 Td (Saved without its pages) Tj ET")
    };
    let art = PdfPage { art: Some([0.0, 0.0, 100.0, 100.0]), entries: entries.into(), ..PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f") };
    std::fs::write(&other, pdf(&[notice, art], None)).unwrap();
    for (range, linked) in [("1", None), ("2", Some(true)), ("1-2", Some(false))] {
        let opens = linked.is_some();
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_path(&mut app, &read).unwrap();
        set(&mut app, "allPages", json!(false));
        set(&mut app, "range", json!(range));
        set(&mut app, "linkPages", json!(true));
        set(&mut app, "path", json!(other));
        let answer = confirm(&mut app);
        assert_eq!(answer.is_ok(), opens, "page {range}: {answer:?}");
        assert!(opens || answer.unwrap_err().contains("only a placeholder page"), "page {range}");
        assert_eq!(is_open(&app), !opens, "page {range}");
        assert_eq!(app.session.documents().len(), documents + usize::from(opens), "page {range}");
        if let Some(linked) = linked {
            assert_eq!(placed_pages(&app).contains(&true), linked, "page {range}");
        }
    }
}

/// A PostScript `.ai` opens whole, as one page: OK refuses a range with a second page and the dialog stays.
#[test]
fn ok_refuses_a_range_outside_a_replacement_postscript_ai() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-postscript");
    let [read, other] = ["read.pdf", "legacy.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor 10 10 50 50 rectfill\nshowpage\n%%EOF\n";
    std::fs::write(&other, ps).unwrap();
    let open = |background: bool, range: Option<&str>, opens: bool| {
        let case = format!("background {background}, range {range:?}");
        let mut app = app_with_files();
        let documents = app.session.documents().len();
        io::open_file(&mut app, &read, background).unwrap();
        let dialog = dialog_id(&app);
        if let Some(range) = range {
            set(&mut app, "allPages", json!(false));
            set(&mut app, "range", json!(range));
        }
        set(&mut app, "path", json!(other));
        if opens {
            confirm(&mut app).unwrap();
            crate::opening::tests::open_ready(&mut app);
            assert_eq!(app.session.documents().len(), documents + 1, "{case}");
        } else {
            let refusal = confirm(&mut app).unwrap_err();
            assert!(refusal.contains("page 2 is out of range (1\u{2013}1)"), "{case}: {refusal}");
            assert_eq!(dialog_id(&app), dialog, "{case}");
            assert_eq!(app.session.documents().len(), documents, "{case}");
            assert!(app.opening.pending.is_empty(), "{case}");
        }
    };
    for (range, opens) in [(None, true), (Some("1"), true), (Some("2"), false), (Some("1-2"), false)] {
        open(false, range, opens);
        crate::opening::tests::with_threads(|| open(true, range, opens));
    }
}

/// OK refuses a `path` it can't read, and one that still waits for its own import options: nothing opens
/// and the dialog stays.
#[test]
fn ok_refuses_a_path_that_is_missing_or_already_opening() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-refused");
    let [read, waiting, missing] = ["read.pdf", "waiting.pdf", "missing.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    std::fs::write(&waiting, pages_to_width(700.0)).unwrap();
    let mut app = app_with_files();
    io::open_path(&mut app, &read).unwrap();
    io::open_path(&mut app, &waiting).unwrap();
    for (path, opening) in [(&missing, false), (&waiting, true)] {
        set(&mut app, "path", json!(path));
        let refusal = confirm(&mut app).unwrap_err();
        assert_eq!(refusal.contains("already opening"), opening, "{path}: {refusal}");
        assert!(is_open(&app), "{path}");
        assert_eq!(app.session.documents().len(), 1, "{path}");
    }
}

#[test]
fn ok_refuses_an_svg_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-svg");
    let [read, other] = ["read.pdf", "other.svg"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    std::fs::write(&other, br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50"><rect width="20" height="20"/></svg>"#).unwrap();
    let mut app = app_with_files();
    io::open_path(&mut app, &read).unwrap();
    let documents = app.session.documents().len();
    let dialog = dialog_id(&app);
    set(&mut app, "path", json!(other));
    let refusal = confirm(&mut app).unwrap_err();
    assert!(refusal.contains(super::import_pdf::NOT_A_PDF), "{refusal}");
    assert_eq!(dialog_id(&app), dialog);
    assert_eq!(app.session.documents().len(), documents);
}

#[test]
fn ok_opens_every_artboard_of_an_ai_saved_without_pdf_compatibility() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-ai");
    let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let mut app = app_with_files();
    app.run("artboard.new", json!({"width": 300, "height": 100, "name": "Second"})).unwrap();
    let saved = app.run("document.save", json!({"format": "ai", "pdfCompatible": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    std::fs::write(&other, bytes).unwrap();

    io::open_path(&mut app, &read).unwrap();
    assert_eq!(field(&app, "linksOn"), json!(true));
    set(&mut app, "path", json!(other));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(artboard_widths(&app), [400.0, 300.0]);
    assert_eq!(app.session.active().unwrap().doc.artboards[1].name, "Second");
}

/// A `path` set to the file of an open document brings its tab forward instead of opening it twice.
#[test]
fn ok_shows_the_open_document_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-tab");
    let [read, saved] = ["read.pdf", "saved.vectorcraft"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    std::fs::write(&saved, vectorcraft_format::save(&vectorcraft_doc::Document::new(50.0, 50.0), false)).unwrap();
    let mut app = app_with_files();
    io::open_path(&mut app, &saved).unwrap();
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let documents = app.session.documents().len();
    io::open_path(&mut app, &read).unwrap();
    set(&mut app, "path", json!(saved));
    confirm(&mut app).unwrap();
    crate::opening::poll(&mut app);
    assert_eq!(app.session.documents().len(), documents);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(saved.as_str()));
}

#[test]
fn ok_shows_the_converted_pdf_tab_for_its_new_path() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-converted");
    let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    write_dated(&other, &pdf(&[PdfPage::new(100.0, 100.0, "")], None), 1_700_000_000);
    let mut app = app_with_files();
    io::open_path(&mut app, &other).unwrap();
    let converted = app.session.active().unwrap();
    assert_eq!(converted.converted_from().unwrap().path, other);
    let uid = converted.uid;
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let documents = app.session.documents().len();
    assert_ne!(app.session.active().unwrap().uid, uid);
    io::open_path(&mut app, &read).unwrap();
    set(&mut app, "path", json!(other));
    confirm(&mut app).unwrap();
    crate::opening::poll(&mut app);
    assert_eq!(app.session.documents().len(), documents);
    assert_eq!(app.session.active().unwrap().uid, uid);

    // That tab holds the art itself: with links set, the file opens again with its page linked.
    io::open_path(&mut app, &read).unwrap();
    set(&mut app, "linkPages", json!(true));
    set(&mut app, "path", json!(other));
    confirm(&mut app).unwrap();
    crate::opening::poll(&mut app);
    assert_eq!(app.session.documents().len(), documents + 1);
    assert_eq!(link_statuses(&mut app).len(), 1);
}

/// Links set for a file whose pages can't be linked, or that has none, leave the tab converted from it as the
/// one to show.
#[test]
fn ok_shows_the_converted_tab_of_a_file_that_opens_without_the_links_set() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-unlinked-tab");
    let read = dir.join("read.pdf").to_string_lossy().into_owned();
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    // The first opens as the art of its editing data, which holds every page.
    for (name, bytes) in [("other.ai", two_pages(true, None)), ("other.png", crate::testing::clipboard::blue_png())] {
        let other = dir.join(name).to_string_lossy().into_owned();
        write_dated(&other, &bytes, 1_700_000_000);
        let mut app = app_with_files();
        io::open_path(&mut app, &other).unwrap();
        let converted = app.session.active().unwrap();
        assert_eq!(converted.converted_from().unwrap().path, other);
        let uid = converted.uid;
        app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
        let documents = app.session.documents().len();
        io::open_path(&mut app, &read).unwrap();
        set(&mut app, "linkPages", json!(true));
        set(&mut app, "path", json!(other));
        confirm(&mut app).unwrap();
        crate::opening::poll(&mut app);
        assert_eq!(app.session.documents().len(), documents, "{name}");
        assert_eq!(app.session.active().unwrap().uid, uid, "{name}");
    }
}

/// A locked place's pages stay within the read root of the request that set `path`, once a person has unlocked
/// that file: a link that leads outside it by then is refused, and one that stays inside is placed.
#[cfg(unix)]
#[test]
fn an_unlocked_place_keeps_the_root_its_path_was_set_in() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-unlocked-scope");
    let [read, link] = ["read.pdf", "in/linked.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::create_dir_all(dir.join("in")).unwrap();
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    for name in ["in/a.pdf", "outside.pdf"] {
        std::fs::write(dir.join(name), other_locked_pages()).unwrap();
    }
    let lead_to = |name: &str| {
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.join(name), &link).unwrap();
    };
    let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap().unwrap();
    for (leads_to, taken) in [("outside.pdf", false), ("in/a.pdf", true)] {
        lead_to("in/a.pdf");
        let mut app = app_with_files();
        app.services.open_reader = Some(Box::new(crate::testing::open_file));
        crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
        confine(Some(&roots), || set(&mut app, "path", json!(link)));
        set(&mut app, "password", json!("second"));
        confirm(&mut app).unwrap();
        assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(false), json!(3)));
        lead_to(leads_to);
        let r = confirm(&mut app);
        assert_eq!(is_open(&app), !taken, "leads to {leads_to}: {r:?}");
        match r {
            Ok(()) => assert!(taken),
            Err(e) => assert!(!taken && e.contains("outside the read root"), "{e}"),
        }
    }
}

/// A path set after a file was unlocked is read in the scope it was set in, not in that of the unlocked file.
#[test]
fn a_path_set_after_unlocking_is_read_in_its_own_scope() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-second-scope");
    let read = dir.join("read.pdf").to_string_lossy().into_owned();
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
    set(&mut app, "password", json!("second"));
    for (folder, bytes, placed) in [("one", other_locked_pages(), false), ("two", pages_to_width(300.0), true)] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        let path = dir.join(folder).join("a.pdf");
        std::fs::write(&path, bytes).unwrap();
        let roots = AutomationRoots::new(&[&dir.join(folder)], &[]).unwrap();
        confine(roots.as_ref(), || set(&mut app, "path", json!(path.to_string_lossy())));
        confirm(&mut app).unwrap();
        assert_eq!(is_open(&app), !placed, "{folder}");
        assert_eq!(app.session.doc().unwrap().selection.objects.is_empty(), !placed, "{folder}");
    }
}

/// The password given with a new `path` is the new file's: the locked file the dialog read need not take
/// it. A wrong one is refused and the dialog stays.
#[test]
fn ok_opens_a_locked_file_its_path_was_set_to_with_the_password_given() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-locked");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, two_pages(false, Some("second"))).unwrap();
    let open = |background: bool| {
        let mut app = app_with_files();
        io::open_file(&mut app, &read, background).unwrap();
        assert_eq!(field(&app, "__locked"), json!(true));
        set(&mut app, "path", json!(other));
        set(&mut app, "password", json!("first"));
        let refusal = confirm(&mut app).unwrap_err();
        assert!(refusal.contains("password is wrong"), "background {background}: {refusal}");
        assert!(is_open(&app), "background {background}");
        set(&mut app, "password", json!("second"));
        confirm(&mut app).unwrap();
        assert!(!is_open(&app), "background {background}");
        crate::opening::tests::open_ready(&mut app);
        let opened = app.session.active().unwrap().title();
        assert!(opened.starts_with("other"), "background {background}: {opened}");
    };
    open(false);
    crate::opening::tests::with_threads(|| open(true));
}

/// Three pages, the last 700 pt wide, that open with the password `second`.
fn other_locked_pages() -> Vec<u8> {
    let page = |width: f64| PdfPage::new(width, 100.0, "0 g 0 0 20 20 re f");
    pdf(&[page(120.0), page(240.0), page(700.0)], Some("second"))
}

/// A place whose locked dialog has its `path` set to another file asks for that file's password, then shows its
/// pages and places the one picked, as it was when it was unlocked.
#[test]
fn placing_a_locked_pdf_with_a_changed_path_unlocks_the_file_set() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-locked");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, other_locked_pages()).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false, "showImportOptions": true})).unwrap();
    assert_eq!(field(&app, "__locked"), json!(true));
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("first"));
    let refusal = confirm(&mut app).unwrap_err();
    assert!(refusal.contains("password is wrong"), "{refusal}");
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(true), json!(0)));
    set(&mut app, "password", json!("second"));
    let (ctx, id) = (ctx(&app), dialog_id(&app).unwrap());
    app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    assert!(try_set(&app, "cropTo", json!("bounding")).is_err(), "no value changes while OK waits");
    confirm(&mut app).unwrap();
    assert_eq!(field(&app, "cropTo"), json!("crop"));
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(false), json!(3)));
    assert_eq!((field(&app, "name"), field(&app, "path")), (json!(other), json!(other)));
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "nothing is placed yet");
    set(&mut app, "page", json!(3));
    std::fs::write(&other, pages_to_width(400.0)).unwrap();
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(placed_width(&mut app), 700.0);
}

/// With Show Import Options off, the first page of the replacement file is placed once it can be read.
#[test]
fn a_place_asking_only_for_the_password_places_the_file_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-password-only");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, other_locked_pages()).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false, "showImportOptions": false})).unwrap();
    assert_eq!(field(&app, "__passwordOnly"), json!(true));
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("second"));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    assert_eq!(placed_width(&mut app), 120.0);

    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::write(&other, import_pdf::tests::large_pdf(false, false)).unwrap();
        let mut app = app_with_files();
        crate::place::run_for_user(&mut app, &json!({"path": read, "link": false, "showImportOptions": false})).unwrap();
        assert_eq!(field(&app, "__passwordOnly"), json!(true));
        app.services.read = Some(Box::new(|_| panic!("the replacement file is left on disk")));
        app.services.open_source = Some(Box::new(|p| fileio::OpenFile::open(std::path::Path::new(p))));
        set(&mut app, "path", json!(other));
        set(&mut app, "password", json!("first"));
        confirm(&mut app).unwrap();
        assert!(!is_open(&app));
        assert!(app.placing.pending.is_empty());
        assert_eq!(placed_width(&mut app), 100.0);
    }
}

/// A file without a password that a locked place's `path` was set to shows its pages, and its page stays linked: the
/// password typed is not used.
#[test]
fn a_locked_place_set_to_a_file_without_a_password_places_it_linked() {
    locked_place_set_to_unencrypted_pdf(&pages_to_width(700.0), 700.0, false);
    #[cfg(not(target_arch = "wasm32"))]
    locked_place_set_to_unencrypted_pdf(&import_pdf::tests::large_pdf(false, false), 200.0, true);
}

fn locked_place_set_to_unencrypted_pdf(bytes: &[u8], width: f64, on_disk: bool) {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-unlocked");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, bytes).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": true})).unwrap();
    assert_eq!(field(&app, "__locked"), true);
    if on_disk {
        app.services.read = Some(Box::new(|_| panic!("the replacement file is left on disk")));
        app.services.open_source = Some(Box::new(|p| fileio::OpenFile::open(std::path::Path::new(p))));
    }
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("first"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount"), field(&app, "password")), (json!(false), json!(2), json!("")));
    set(&mut app, "page", json!(2));
    #[cfg(not(target_arch = "wasm32"))]
    if on_disk {
        let ctx = ctx(&app);
        import_pdf::pump(&mut app, &ctx);
        assert!(!import_pdf::tests::shown(&app).1);
    }
    confirm(&mut app).unwrap();
    assert_eq!(placed_width(&mut app), width);
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked: {:?}", placed.kind);
}

fn locked_place_set_to_postscript_ai(dir: &vectorcraft_testkit::TempDir) -> VectorcraftApp {
    let [read, other] = ["read.pdf", "legacy.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor 10 10 50 50 rectfill\nshowpage\n%%EOF\n";
    std::fs::write(&other, ps).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": true})).unwrap();
    assert_eq!(field(&app, "__locked"), json!(true));
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("first"));
    app
}

/// A PostScript `.ai` file has no pages to pick: a locked place whose `path` was set to one places it, linked, at once.
#[test]
fn a_locked_place_set_to_a_postscript_ai_places_it() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-postscript");
    let mut app = locked_place_set_to_postscript_ai(&dir);
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked: {:?}", placed.kind);
}

#[test]
fn a_locked_place_set_to_a_postscript_ai_stays_locked_when_placement_is_refused() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-postscript-refused");
    let mut app = locked_place_set_to_postscript_ai(&dir);
    set(&mut app, "cropTo", json!("trim"));
    let refusal = confirm(&mut app).unwrap_err();
    assert!(refusal.contains("only PDF pages have art, trim, bleed and media boxes"), "{refusal}");
    assert!(is_open(&app));
    assert_eq!(field(&app, "__locked"), json!(true));
}

/// A `path` a locked place can't use is refused and the file the dialog read stays: with its path back, its own
/// password unlocks it without reading it again.
#[test]
fn a_locked_place_keeps_its_file_when_the_path_set_is_refused() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-refused");
    let [read, svg, txt, missing, damaged, notice] =
        ["read.pdf", "art.svg", "art.txt", "missing.pdf", "damaged.ai", "notice.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"/>"#).unwrap();
    std::fs::write(&txt, two_pages(false, None)).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
    std::fs::write(&damaged, b"%PDF-1.7\n").unwrap();
    // The page is only a notice, and the editing data it stands for doesn't read.
    let page = "BT /F1 12 Tf 10 50 Td (Saved without its pages) Tj ET";
    std::fs::write(&notice, ai::ai(b"%AI12_CompressedData not zlib", page)).unwrap();
    for (path, reason) in
        [(&svg, Some("not a PDF")), (&txt, Some("not a PDF")), (&missing, None), (&damaged, None), (&notice, Some("its editing data can't be read"))]
    {
        set(&mut app, "path", json!(path));
        set(&mut app, "password", json!("first"));
        let refusal = confirm(&mut app).unwrap_err();
        assert!(reason.is_none_or(|reason| refusal.contains(reason)), "{path}: {refusal}");
        assert_eq!(field(&app, "__locked"), json!(true), "{path}");
    }
    std::fs::remove_file(&read).unwrap();
    set(&mut app, "path", json!(read));
    set(&mut app, "password", json!("first"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(false), json!(2)));
}

/// A locked place with `editingData: false` whose `path` was set to a `.ai` saved without PDF compatibility places the file
/// linked, because a linked page is read with the editing data. An embedded place of it is refused and stays locked, and so
/// is one of a `.ai` whose page can't be read.
#[test]
fn a_locked_place_without_editing_data_takes_an_ai_without_pdf_compatibility_only_linked() {
    for link in [true, false] {
        let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-editing-data");
        let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
        std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
        let mut app = app_with_files();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let saved = app.run("document.save", json!({"format": "ai", "pdfCompatible": false})).unwrap();
        std::fs::write(&other, vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
        crate::place::run_for_user(&mut app, &json!({"path": read, "link": link, "editingData": false})).unwrap();
        assert_eq!(field(&app, "__locked"), json!(true), "link: {link}");
        set(&mut app, "path", json!(other));
        set(&mut app, "password", json!("first"));
        let answer = confirm(&mut app);
        if link {
            answer.unwrap();
            assert!(!is_open(&app));
            let st = app.session.active().unwrap();
            let placed = st.doc.node(st.selection.objects[0]).unwrap();
            assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked: {:?}", placed.kind);
        } else {
            let refusal = answer.unwrap_err();
            assert!(refusal.contains("only a placeholder page"), "{refusal}");
            assert_eq!(field(&app, "__locked"), json!(true));
            // A page that can't be read is refused for its own reason.
            let damaged = dir.join("damaged.ai").to_string_lossy().into_owned();
            let content = "/DecodeParms << /Predictor 12 /Columns 0 >>";
            std::fs::write(&damaged, ai::ai_with_content(b"%AI12_CompressedData not zlib", ai::page_pdf(), content)).unwrap();
            set(&mut app, "path", json!(damaged));
            set(&mut app, "password", json!("first"));
            let refusal = confirm(&mut app).unwrap_err();
            assert!(refusal.contains("has decode parameters that can't be applied"), "{refusal}");
            assert_eq!(field(&app, "__locked"), json!(true));
        }
    }
}

/// One page with art is enough for a `.ai` a locked place's `path` was set to: the page beside a notice can be
/// picked, although no page states a box for its art.
#[test]
fn a_locked_place_takes_a_file_with_a_notice_beside_a_page_of_art() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-notice");
    let [read, other] = ["read.pdf", "other.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    let page = |width: f64, content: &str| PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: "/PieceInfo << /Editor << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into(),
        ..PdfPage::new(width, 100.0, content)
    };
    let notice = page(100.0, "BT /F1 12 Tf 10 50 Td (Saved without its pages) Tj ET");
    std::fs::write(&other, pdf(&[notice, page(300.0, "0 g 0 0 300 100 re f")], None)).unwrap();
    let mut app = app_with_files();
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("first"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "pageCount")), (json!(false), json!(2)));
    set(&mut app, "page", json!(2));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app), "the page is placed");
}

/// A prefix read rejects other content even when the extension suggests PDF or AI.
#[test]
fn a_locked_place_reads_only_the_start_of_a_file_that_is_not_a_pdf() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-head");
    let [read, other, svg, fake_pdf, fake_ai] =
        ["read.pdf", "other.pdf", "art.svg", "fake.pdf", "fake.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, other_locked_pages()).unwrap();
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"/>"#).unwrap();
    for path in [&fake_pdf, &fake_ai] {
        std::fs::write(path, [b'x'; 8192]).unwrap();
    }
    let mut app = app_with_files();
    let whole = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let reads = std::rc::Rc::clone(&whole);
    app.services.read = Some(Box::new(move |path: &str| {
        reads.borrow_mut().push(path.to_string());
        std::fs::read(path).map_err(|e| e.to_string())
    }));
    app.services.read_head = Some(Box::new(|path: &str, max: usize| {
        let mut bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        bytes.truncate(max);
        Ok(bytes)
    }));
    crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
    whole.borrow_mut().clear();
    for path in [&svg, &fake_pdf, &fake_ai] {
        set(&mut app, "path", json!(path));
        let refusal = confirm(&mut app).unwrap_err();
        assert!(whole.borrow().is_empty(), "{path}: read the whole file");
        assert!(refusal.contains("not a PDF"), "{path}: {refusal}");
    }
    set(&mut app, "path", json!(other));
    set(&mut app, "password", json!("second"));
    confirm(&mut app).unwrap();
    assert_eq!(field(&app, "pageCount"), json!(3));
    assert_eq!(*whole.borrow(), [other]);
}

/// The Text choice of a locked place starts again for the file its `path` was set to: from the preference for a PDF,
/// from Editable for a `.ai` file. One set in the dialog stays, also when it is the one shown.
#[test]
fn a_locked_place_starts_the_text_choice_of_the_file_its_path_was_set_to() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-place-path-text");
    let [plain, ai] = ["plain.pdf", "art.ai"].map(|name| dir.join(name).to_string_lossy().into_owned());
    for path in [&plain, &ai] {
        std::fs::write(path, text_pdf(2, false, Some("pw"))).unwrap();
    }
    for (read, other, picked, expected) in [
        (&ai, &plain, None, "outlines"),
        (&plain, &ai, None, "text"),
        (&plain, &ai, Some(["text", "outlines"]), "outlines"),
        (&ai, &plain, Some(["text", "text"]), "text"),
    ] {
        let mut app = app_with_files();
        set_pdf_text(&mut app, "outlines");
        crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
        for choice in picked.into_iter().flatten() {
            set(&mut app, "textAs", json!(choice));
        }
        set(&mut app, "path", json!(other));
        set(&mut app, "password", json!("pw"));
        confirm(&mut app).unwrap();
        assert_eq!((field(&app, "__locked"), field(&app, "textAs")), (json!(false), json!(expected)), "{read} to {other}, picked {picked:?}");
    }
}

/// A `path` that spells the file the dialog read another way is read when OK opens it, as any other path is.
#[test]
fn ok_reads_the_file_again_when_its_path_is_spelled_another_way() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-spelled");
    let read = dir.join("read.pdf").to_string_lossy().into_owned();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let spelled = dir.join("sub").join("..").join("read.pdf").to_string_lossy().into_owned();
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    let mut app = app_with_files();
    io::open_path(&mut app, &read).unwrap();
    std::fs::write(&read, pages_to_width(700.0)).unwrap();
    set(&mut app, "path", json!(spelled));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [100.0, 700.0]);
}

/// A saved `.ai` with several artboards carries its VectorCraft document: opening it restores that
/// document (artboards, layers) instead of asking which pages to import.
#[test]
fn opening_a_saved_ai_with_several_artboards_restores_it_without_asking() {
    let mut app = app();
    app.run("artboard.new", json!({"width": 200, "height": 100, "name": "Second"})).unwrap();
    app.run("layer.new", json!({"name": "Front"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let saved = app.run("document.save", json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    assert!(vectorcraft_pdf::info(&bytes, None).unwrap().pages.len() > 1, "a page per artboard");

    io::open_bytes(&mut app, "two.ai", &bytes, Some("/tmp/two.ai".into())).unwrap();
    assert!(!is_open(&app), "no Import PDF dialog");
    assert_eq!(app.session.documents().len(), 2);
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.artboards.len(), 2);
    assert_eq!(doc.artboards[1].name, "Second");
    assert!(doc.layers.iter().any(|l| l.name.as_deref() == Some("Front")), "layers come back");
}

/// A PDF without a VectorCraft document still asks, and placing a saved `.ai` still asks for the page.
#[test]
fn placing_a_saved_ai_still_asks_for_the_page() {
    let mut app = app();
    app.run("artboard.new", json!({"width": 200, "height": 100})).unwrap();
    let saved = app.run("document.save", json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    assert!(import_pdf::offer(&mut app, "two.ai", &bytes, None, Some(&json!({}))));
    assert_eq!(field(&app, "mode"), "place");
}

/// Two pages, 100 and 200 pt wide; with `editing_data` the first page has the keys of an editor's
/// copy of the art.
fn two_pages(editing_data: bool, password: Option<&str>) -> Vec<u8> {
    let mut first = PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f");
    if editing_data {
        first.entries = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into();
    }
    pdf(&[first, PdfPage::new(200.0, 100.0, "1 0 0 rg 0 0 30 30 re f")], password)
}

/// Two 100 pt pages and, on the first, editing data with two artboards to match and a layer of its
/// own, which draws the square the first page draws.
fn two_pages_with_a_layer_in_the_editing_data(layer: &str, with_trim_box: bool) -> Vec<u8> {
    let point = |x: i32, y: i32, n: u8| format!("%_{x} {y} /RealPointRelToROrigin\n%_ (PositionPoint{n}) ,\n");
    let board = |top: i32| format!("%_/Dictionary :\n{}{}%_; ,\n", point(0, top, 1), point(100, top - 100, 2));
    let boards = format!("%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n", board(100), board(-50));
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(10.0, 10.0, 30.0, 30.0));
    let data = ai::editing_data(100.0, 100.0, &format!("{boards}{}", ai::layer(layer, &art)));
    let page = |content| {
        let edge = if with_trim_box { 120.0 } else { 100.0 };
        let mut page = PdfPage::new(edge, edge, content);
        page.trim = with_trim_box.then_some([10.0, 10.0, 110.0, 110.0]);
        page
    };
    let mut first = page("0 0 0 1 k 10 10 20 20 re f");
    first.entries = format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(2));
    let stream = format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len());
    pdf_with(&[first, page("")], &[&stream], None)
}

/// #6135: the editing data of a `.ai` holds every artboard, so opening one asks nothing, opens
/// them all and reads the art from that data: the layer is in nothing else.
#[test]
fn opening_an_ai_with_editing_data_reads_it_without_asking() {
    let mut app = app();
    let bytes = two_pages_with_a_layer_in_the_editing_data("Only in the editing data", false);
    io::open_bytes(&mut app, "two.ai", &bytes, Some("/tmp/two.ai".into())).unwrap();
    assert!(!is_open(&app), "no Import PDF dialog");
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(artboard_widths(&app), [100.0, 100.0]);
    let layers = &app.session.active().unwrap().doc.layers;
    assert!(layers.iter().any(|l| l.name.as_deref() == Some("Only in the editing data")), "read from the editing data");
    assert!(!import_pdf::offer(&mut app, "two.ait", &bytes, None, None), "a template too");
    assert!(!is_open(&app));
}

/// A PDF with editing data opens on its trim boxes when no box is named. Opening one, Crop To starts
/// on Trim Box, also once a password unlocks it, and OK with it left so names no box: the pages open
/// on their trim boxes, as without the dialog. Picking Crop Box opens the crop boxes, and a place
/// starts on Crop Box.
#[test]
fn opening_a_pdf_with_editing_data_keeps_its_trim_boxes_unless_a_box_is_picked() {
    let trimmed = |password: Option<&str>| {
        let mut first = PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f");
        first.entries = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into();
        first.trim = Some([10.0, 10.0, 90.0, 90.0]);
        let mut second = PdfPage::new(200.0, 100.0, "1 0 0 rg 0 0 30 30 re f");
        second.trim = Some([10.0, 10.0, 190.0, 90.0]);
        pdf(&[first, second], password)
    };
    let mut app = app();
    assert!(import_pdf::offer(&mut app, "two.pdf", &trimmed(None), None, None));
    assert_eq!(field(&app, "cropTo"), "trim");
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [80.0, 180.0], "the trim boxes");

    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "two.pdf", &trimmed(None), None, None));
    set(&mut app, "cropTo", json!("crop"));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [100.0, 200.0], "an explicit crop box");

    let bytes = two_pages_with_a_layer_in_the_editing_data("An editable layer", true);
    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "readable.pdf", &bytes, None, None));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [100.0, 100.0], "the trim boxes match the artboards in the editing data");
    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "readable.pdf", &bytes, None, None));
    set(&mut app, "cropTo", json!("crop"));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [120.0, 120.0], "the crop boxes override the artboards in the editing data");

    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "locked.pdf", &trimmed(Some("pw")), None, None));
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "cropTo")), (json!(false), json!("trim")), "unlocked");

    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "locked.pdf", &trimmed(Some("pw")), None, None));
    set(&mut app, "cropTo", json!("media"));
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    set(&mut app, "cropTo", json!("crop"));
    confirm(&mut app).unwrap();
    assert_eq!(artboard_widths(&app), [100.0, 200.0]);

    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "two.pdf", &trimmed(None), None, Some(&json!({}))));
    assert_eq!(field(&app, "cropTo"), "crop", "a place");
}

/// A `.ai` whose editing data can't be read asks nothing either, and every page opens from the PDF
/// part. Asking at that point is #6134.
#[test]
fn opening_an_ai_with_unreadable_editing_data_opens_every_page_without_asking() {
    let mut app = app();
    io::open_bytes(&mut app, "two.ai", &two_pages(true, None), Some("/tmp/two.ai".into())).unwrap();
    assert!(!is_open(&app), "no Import PDF dialog");
    assert_eq!(artboard_widths(&app), [100.0, 200.0]);
}

/// #6135: the dialog stays for what still has something to ask: a PDF, even one with editing data
/// keys, a `.ai` that is only a PDF, a password, and Place.
#[test]
fn the_import_dialog_stays_where_there_is_something_to_ask() {
    for (name, bytes) in [("two.pdf", two_pages(true, None)), ("two.ai", two_pages(false, None))] {
        let mut app = app();
        assert!(import_pdf::offer(&mut app, name, &bytes, None, None), "{name}");
        assert_eq!((field(&app, "mode"), field(&app, "pageCount")), (json!("open"), json!(2)), "{name}");
    }

    let mut app = app();
    assert!(import_pdf::offer(&mut app, "locked.ai", &two_pages(true, Some("pw")), None, None));
    assert_eq!(field(&app, "__locked"), true);

    let mut app = self::app();
    assert!(import_pdf::offer(&mut app, "two.ai", &two_pages(true, None), None, Some(&json!({}))));
    assert_eq!(field(&app, "mode"), "place");
}

/// `pages` pages, each showing "AB" in a font the file names without embedding it.
fn text_pages(pages: usize) -> Vec<u8> {
    text_pdf(pages, false, None)
}

fn text_pdf(pages: usize, editors_copy: bool, password: Option<&str>) -> Vec<u8> {
    let font = format!("/Font << /F1 {} 0 R >>", first_extra(pages));
    let mut page = PdfPage { resources: font, ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 40 Tm (AB) Tj ET") };
    if editors_copy {
        page.entries = "/PieceInfo << /Illustrator << /Private << /AIPDFPrivateData1 7 /NumBlock 1 >> >> >>".into();
    }
    pdf_with(&vec![page; pages], &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"], password)
}

/// The type objects of the active document.
fn type_objects(app: &VectorcraftApp) -> usize {
    let mut n = 0;
    app.session.active().unwrap().doc.walk(|node| n += usize::from(matches!(node.kind, NodeKind::Text(_))));
    n
}

fn set_pdf_text(app: &mut VectorcraftApp, value: &str) {
    app.run("prefs.set", json!({"key": "pdfTextAs", "value": value})).unwrap();
}

/// The Import PDF dialog is closed; the fonts the open asked about are let go.
fn opened(app: &mut VectorcraftApp) {
    assert!(!is_open(app), "the Import PDF dialog closed");
    app.ui.pending_fonts.clear();
}

#[test]
fn ok_keeps_text_editable_in_a_replacement_pdf_with_an_editors_copy() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-text");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, text_pages(2)).unwrap();
    std::fs::write(&other, text_pdf(2, true, None)).unwrap();
    let open = |background: bool| {
        let mut app = app_with_files();
        set_pdf_text(&mut app, "outlines");
        io::open_file(&mut app, &read, background).unwrap();
        assert_eq!(field(&app, "textAs"), "outlines");
        set(&mut app, "path", json!(other));
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        assert_eq!(type_objects(&app), 2);
    };
    open(false);
    crate::opening::tests::with_threads(|| open(true));
}

#[test]
fn ok_uses_the_text_preference_for_a_plain_replacement_pdf() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-outlines");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, text_pdf(2, true, None)).unwrap();
    std::fs::write(&other, text_pages(2)).unwrap();
    let open = |background: bool, check_links: bool| {
        let mut app = app_with_files();
        set_pdf_text(&mut app, "outlines");
        io::open_file(&mut app, &read, background).unwrap();
        assert_eq!(field(&app, "textAs"), "text");
        assert_eq!(field(&app, "linksOn"), true);
        if check_links {
            set(&mut app, "linkPages", json!(true));
        }
        set(&mut app, "path", json!(other));
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(type_objects(&app), 0);
        assert_eq!(link_statuses(&mut app).is_empty(), !check_links);
        if !check_links {
            assert!(vectorcraft_pdf::holds_outlines(&app.session.active().unwrap().doc));
        }
    };
    for check_links in [false, true] {
        open(false, check_links);
        crate::opening::tests::with_threads(|| open(true, check_links));
    }
}

/// `linkPages` and `textAs` as set apply to the file `path` was set to, also when the file the dialog read
/// starts on Outlines and so shows no links, or shows the Text choice that was set already.
#[test]
fn ok_opens_a_replacement_with_the_links_and_the_text_choice_that_were_set() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-choices");
    let [plain, copy] = ["plain.pdf", "copy.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&plain, text_pages(2)).unwrap();
    std::fs::write(&copy, text_pdf(2, true, None)).unwrap();
    let open = |background: bool, read: &str, set_first: (&str, serde_json::Value), other: &str| {
        let mut app = app_with_files();
        set_pdf_text(&mut app, "outlines");
        io::open_file(&mut app, read, background).unwrap();
        // Without links the pages hold the text.
        set(&mut app, "linkPages", json!(false));
        set(&mut app, set_first.0, set_first.1);
        set(&mut app, "path", json!(other));
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        app
    };
    for background in [false, true] {
        let check = || {
            let mut app = open(background, &plain, ("linkPages", json!(true)), &copy);
            assert_eq!(link_statuses(&mut app).len(), 2, "background {background}: both pages are linked");
            let app = open(background, &copy, ("textAs", json!("text")), &plain);
            assert_eq!(type_objects(&app), 2, "background {background}: the text stays editable");
        };
        if background { crate::opening::tests::with_threads(check) } else { check() }
    }
}

/// OK keeps a Text choice picked in the dialog when the file it opened is a PDF the preference applies to,
/// whatever the file the dialog read was.
#[test]
fn ok_keeps_the_text_choice_by_the_replacement_it_opened() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-open-path-keeps-text");
    let [plain, copy] = ["plain.pdf", "copy.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&plain, text_pages(2)).unwrap();
    std::fs::write(&copy, text_pdf(2, true, None)).unwrap();
    let open = |background: bool| {
        for (read, other, kept) in [(&plain, &copy, "text"), (&copy, &plain, "outlines")] {
            let mut app = app_with_files();
            io::open_file(&mut app, read, background).unwrap();
            set(&mut app, "textAs", json!("outlines"));
            set(&mut app, "path", json!(other));
            confirm(&mut app).unwrap();
            crate::opening::tests::open_ready(&mut app);
            opened(&mut app);
            assert_eq!(app.session.documents().len(), 2, "background {background}: {other}");
            assert_eq!(app.session.prefs.pdf_text_as, kept, "background {background}: {other}");
        }
    };
    open(false);
    crate::opening::tests::with_threads(|| open(true));
}

/// A locked PDF starts on the Text preference. Unlocked and found to carry an editor's copy of its art, it
/// goes back to Editable, unless the choice was set, also to the one shown.
#[test]
fn a_text_choice_set_before_unlocking_stays() {
    for (set_first, text_as) in [(false, "text"), (true, "outlines")] {
        let mut app = app();
        set_pdf_text(&mut app, "outlines");
        io::open_bytes(&mut app, "locked.pdf", &text_pdf(2, true, Some("pw")), None).unwrap();
        assert_eq!((field(&app, "__locked"), field(&app, "textAs")), (json!(true), json!("outlines")));
        if set_first {
            set(&mut app, "textAs", json!("outlines"));
        }
        set(&mut app, "password", json!("pw"));
        confirm(&mut app).unwrap();
        assert_eq!((field(&app, "__locked"), field(&app, "textAs")), (json!(false), json!(text_as)));
        confirm(&mut app).unwrap();
        opened(&mut app);
        assert_eq!(type_objects(&app), if set_first { 0 } else { 2 });
    }
}

/// A file `path` was set to by a request with a read root is read inside that root when a person chooses OK:
/// a link that leads outside it by then is refused, to open the file and to place it.
#[cfg(unix)]
#[test]
fn a_persons_ok_reads_a_path_a_request_set_inside_its_root() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-path-scope");
    let [read, link] = ["read.pdf", "in/linked.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::create_dir_all(dir.join("in")).unwrap();
    std::fs::write(&read, pages_to_width(200.0)).unwrap();
    for name in ["in/a.pdf", "outside.pdf"] {
        std::fs::write(dir.join(name), pages_to_width(700.0)).unwrap();
    }
    let lead_to = |name: &str| {
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.join(name), &link).unwrap();
    };
    let roots = AutomationRoots::new(&[&dir.join("in")], &[]).unwrap().unwrap();
    for (place, by_request, leads_to, taken) in [
        (false, true, "outside.pdf", false),
        (false, true, "in/a.pdf", true),
        (false, false, "outside.pdf", true),
        (true, true, "outside.pdf", false),
        (true, true, "in/a.pdf", true),
    ] {
        let case = format!("place: {place}, set by a request: {by_request}, leads to {leads_to}");
        lead_to("in/a.pdf");
        let mut app = app_with_files();
        if place {
            crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
        } else {
            io::open_path(&mut app, &read).unwrap();
        }
        if by_request {
            confine(Some(&roots), || set(&mut app, "path", json!(link)));
        } else {
            set(&mut app, "path", json!(link));
        }
        lead_to(leads_to);
        let r = confirm(&mut app);
        assert_eq!(is_open(&app), !taken, "{case}: {r:?}");
        match r {
            Ok(()) => assert!(taken, "{case}"),
            Err(e) => assert!(!taken && e.contains("outside the read root"), "{case}: {e}"),
        }
        let placed = !app.session.doc().unwrap().selection.objects.is_empty();
        assert_eq!((app.session.documents().len(), placed), (if taken && !place { 2 } else { 1 }, taken && place), "{case}");
    }
}

/// The Text choice starts from the Import PDF Text As preference (Editable by default), Outlines opens the
/// pages' text as outlines, and OK keeps the choice for the next PDF. Outlines clears and dims
/// Import PDF pages as links (`linkPages` refuses it).
#[test]
fn the_text_choice_opens_text_as_outlines_and_is_kept() {
    let mut app = app();
    assert_eq!(app.session.prefs.pdf_text_as, "text");
    io::open_bytes(&mut app, "two.pdf", &text_pages(2), None).unwrap();
    assert_eq!(field(&app, "textAs"), "text", "Editable by default");
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 2, "one type object per page");
    assert_eq!(app.session.prefs.pdf_text_as, "text");

    io::open_bytes(&mut app, "two.pdf", &text_pages(2), None).unwrap();
    set(&mut app, "textAs", json!("outlines"));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 0, "the text is outlines");
    assert_eq!(app.session.prefs.pdf_text_as, "outlines", "OK keeps the choice");

    // The next PDF starts from Outlines; a file it could link opens unlinked while Outlines is picked.
    io::open_bytes(&mut app, "/tmp/two.pdf", &text_pages(2), Some("/tmp/two.pdf".into())).unwrap();
    assert_eq!(field(&app, "textAs"), "outlines");
    assert_eq!(field(&app, "linksOn"), false, "Outlines: not linked");
    set(&mut app, "textAs", json!("text"));
    assert_eq!(field(&app, "linksOn"), true, "Editable: All links the pages again");
}

/// Off the UI thread, OK keeps the Text choice once the file has been read and opens. A read that fails is
/// reported, and the Import PDF Text As preference stays as it was.
#[test]
fn a_background_open_keeps_the_text_choice_only_once_the_file_opens() {
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        io::open_bytes(&mut app, "two.pdf", &text_pages(2), Some("two.pdf".into())).unwrap();
        set(&mut app, "textAs", json!("outlines"));
        confirm(&mut app).unwrap();
        assert!(!is_open(&app));
        assert_eq!(app.session.prefs.pdf_text_as, "text", "not kept while the file is read");
        crate::opening::tests::fail_reads(&mut app, "the file is damaged");
        crate::opening::poll(&mut app);
        assert_eq!(app.session.documents().len(), 1, "nothing opened");
        assert!(crate::dialogs::confirm::open_message(&app).is_some(), "the failure is reported in a dialog");
        assert_eq!(app.session.prefs.pdf_text_as, "text", "a read that fails keeps nothing");

        let mut app = self::app();
        io::open_bytes(&mut app, "two.pdf", &text_pages(2), Some("two.pdf".into())).unwrap();
        set(&mut app, "textAs", json!("outlines"));
        confirm(&mut app).unwrap();
        assert_eq!(app.session.prefs.pdf_text_as, "text", "not kept while the file is read");
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(type_objects(&app), 0, "the text is outlines");
        assert_eq!(app.session.prefs.pdf_text_as, "outlines", "kept once the file opens");

        let mut app = self::app();
        io::open_bytes(&mut app, "two.pdf", &text_pages(2), Some("two.pdf".into())).unwrap();
        set(&mut app, "textAs", json!("outlines"));
        confirm(&mut app).unwrap();
        assert_eq!(crate::opening::cancel_all(&mut app)["cancelled"], 1);
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(app.session.documents().len(), 1, "the canceled read opens nothing");
        assert_eq!(app.session.prefs.pdf_text_as, "text", "the canceled read keeps nothing");
    });
}

#[test]
fn a_background_ai_open_keeps_the_implicit_pdf_text_preference() {
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        set_pdf_text(&mut app, "outlines");
        app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
        io::open_bytes(&mut app, "two.ai", &text_pages(2), Some("two.ai".into())).unwrap();
        assert_eq!(field(&app, "textAs"), "outlines");
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        assert_eq!(type_objects(&app), 0, "the background open uses its displayed default");
    });
}

/// A profile question and any remaining read must finish before the Text choice is kept.
#[test]
fn import_pdf_text_choice_waits_for_profile_approval_and_installation() {
    const CHILD: &str = "VECTORCRAFT_TEST_PDF_PROFILE_COMPLETION";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide, so change them in a separate process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "dialogs::tests_import_pdf::import_pdf_text_choice_waits_for_profile_approval_and_installation", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated PDF profile test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    for (background, queued, outcome) in [
        (false, false, "open"),
        (false, false, "cancel"),
        (false, true, "open"),
        (false, true, "cancel"),
        (false, true, "gone"),
        (true, false, "open"),
        (true, false, "cancel"),
        (true, false, "fail"),
        (true, false, "cancelRead"),
        (true, true, "open"),
        (true, true, "cancel"),
        (true, true, "gone"),
        (true, true, "fail"),
        (true, true, "cancelRead"),
    ] {
        let run = || pdf_profile_completion(background, queued, outcome);
        if background {
            crate::opening::tests::with_threads(run);
        } else {
            run();
        }
    }
}

fn pdf_profile_completion(background: bool, queued: bool, outcome: &str) {
    use craft::color_ui::ui::ProfileMismatchDialog;
    let mut app = app();
    app.run("edit.colorSettings", json!({"askMissingOpen": true})).unwrap();
    io::open_bytes(&mut app, "two.pdf", &text_pages(2), Some("two.pdf".into())).unwrap();
    set(&mut app, "textAs", json!("outlines"));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    if queued {
        super::confirm::tell(&mut app, "Waiting", "");
    }
    if background {
        crate::opening::tests::open_ready(&mut app);
    }
    let context = ctx(&app);
    super::profile_mismatch::pump(&mut app, &context);
    assert_eq!(app.session.prefs.pdf_text_as, "text", "waiting: background={background}, queued={queued}, outcome={outcome}");
    assert_eq!(app.session.documents().len(), 1);
    let dialogs = app.dialogs().unwrap();
    if queued {
        if background {
            // A modal holds delivery of a background result, before its profile question can queue.
            assert_eq!(app.opening.pending.len(), 1, "the read waits behind the message");
            assert!(app.queued_profile_opens.is_empty(), "the result has not reached the profile queue");
        } else {
            assert_eq!(app.queued_profile_opens.len(), 1);
        }
        let id = dialogs.with(|h| h.get::<super::confirm::Message>().unwrap().id());
        dialogs.with(|h| h.cancel_by_id(&context, id));
        super::confirm::pump(&mut app, &context);
        if background {
            crate::opening::tests::open_ready(&mut app);
        }
        if outcome == "gone" {
            app.run("edit.colorSettings", json!({"askMissingOpen": false})).unwrap();
        }
        super::profile_mismatch::pump(&mut app, &context);
    }
    if !(queued && outcome == "gone" && !background) {
        let id = dialogs.with(|h| h.get::<ProfileMismatchDialog>().unwrap().id());
        if outcome == "cancel" {
            dialogs.with(|h| h.cancel_by_id(&context, id));
        } else {
            dialogs.with(|h| h.confirm_by_id(&context, id));
        }
        super::profile_mismatch::pump(&mut app, &context);
    }
    if background && outcome != "cancel" {
        assert_eq!(app.opening.pending.len(), 1, "the remaining read runs in the background");
        assert_eq!(app.session.prefs.pdf_text_as, "text", "approval alone keeps nothing");
        assert_eq!(app.session.documents().len(), 1);
        match outcome {
            "fail" => crate::opening::tests::fail_reads(&mut app, "remaining read failed"),
            "cancelRead" => {
                crate::opening::cancel_all(&mut app);
            }
            _ => {}
        }
        crate::opening::tests::open_ready(&mut app);
    }
    let success = matches!(outcome, "open" | "gone");
    assert_eq!(app.session.documents().len(), if success { 2 } else { 1 });
    assert_eq!(app.session.prefs.pdf_text_as, if success { "outlines" } else { "text" });
    if success {
        assert_eq!(type_objects(&app), 0, "the chosen outlines opened");
    }
    if outcome == "fail" {
        assert!(super::confirm::open_message(&app).is_some(), "the remaining read failure is reported");
    }
}

/// A PDF that opens without the dialog (one page) takes the Import PDF Text As preference, unless the open
/// gives `textAs`; a `.ai` file opens as it says.
#[test]
fn a_pdf_opened_without_the_dialog_takes_the_pdf_text_preference() {
    let mut app = app();
    let one = text_pages(1);
    io::open_bytes(&mut app, "one.pdf", &one, None).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 1, "Editable by default");
    set_pdf_text(&mut app, "outlines");
    io::open_bytes(&mut app, "one.pdf", &one, None).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 0, "Outlines");
    io::open_document(&mut app, "one.pdf", &one, None, &json!({"textAs": "text"})).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 1, "an open that gives textAs keeps it");
    io::open_document(&mut app, "one.ai", &one, None, &json!({})).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 1, "a .ai file opens as it says");
    // In the dialog too, a .ai file starts from Editable, and its choice is not kept for PDFs.
    assert!(import_pdf::offer(&mut app, "two.ai", &two_pages(false, None), None, None));
    assert_eq!(field(&app, "textAs"), "text", "a .ai file starts from Editable");
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(app.session.prefs.pdf_text_as, "outlines", "the preference stays");
    assert!(!app.session.prefs.pdf_text_as_for_ai);
    app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
    io::open_document(&mut app, "one.ai", &one, None, &json!({})).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 0, "opt-in applies to imported AI text");
    assert!(import_pdf::offer(&mut app, "two.ai", &two_pages(false, None), None, None));
    assert_eq!(field(&app, "textAs"), "outlines");
    set(&mut app, "textAs", json!("text"));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(app.session.prefs.pdf_text_as, "outlines", "an AI choice stays local");
    // An open with linkPages keeps the file's own text, which linked pages show.
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-text-link-pages");
    let path = dir.join("one.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, &one).unwrap();
    io::open_document(&mut app, &path, &one, Some(path.clone()), &json!({"linkPages": true})).unwrap();
    opened(&mut app);
    assert_eq!(placed_pages(&app), [true], "opened linked");
}

/// Placing a page embedded takes the Text choice (and the preference when no dialog asks); a
/// linked place shows the file's own text, so the choice is dimmed and not sent.
#[test]
fn the_text_choice_applies_to_embedded_places_only() {
    let mut app = app();
    // `textAs: null` leaves the param out: the dialog's choice is sent.
    place(&mut app, &text_pages(2), json!({"link": false, "textAs": null})).unwrap();
    assert_eq!(field(&app, "textAs"), "text");
    set(&mut app, "textAs", json!("outlines"));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 0, "placed as outlines");
    assert_eq!(app.session.prefs.pdf_text_as, "outlines");
    // One page asks nothing: placed by the user, it takes the preference.
    let one = json!({"name": "one.pdf", "dataBase64": vectorcraft_format::base64_encode(&text_pages(1))});
    crate::place::run_for_user(&mut app, &one).unwrap();
    assert_eq!(type_objects(&app), 0, "the preference");
    set_pdf_text(&mut app, "text");
    crate::place::run_for_user(&mut app, &one).unwrap();
    assert_eq!(type_objects(&app), 1);

    // Linked: the choice is not sent, and OK leaves the preference as it is.
    set_pdf_text(&mut app, "outlines");
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-text-linked");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, text_pages(2)).unwrap();
    assert!(import_pdf::offer(&mut app, &path, &text_pages(2), Some(path.clone()), Some(&json!({"link": true}))));
    confirm(&mut app).unwrap();
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked: {:?}", placed.kind);
    assert_eq!(app.session.prefs.pdf_text_as, "outlines");

    // A place that gives `textAs: "outlines"` with Link on is embedded as outlines, as without the dialog.
    set_pdf_text(&mut app, "text");
    assert!(import_pdf::offer(&mut app, &path, &text_pages(2), Some(path.clone()), Some(&json!({"link": true, "textAs": "outlines"}))));
    assert_eq!(field(&app, "textAs"), "outlines");
    let before = type_objects(&app);
    confirm(&mut app).unwrap();
    opened(&mut app);
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(!matches!(placed.kind, NodeKind::PlacedDocument(_)), "embedded: {:?}", placed.kind);
    assert_eq!(type_objects(&app), before, "placed as outlines");
}

/// Two pages, each showing "WAVE" in a font that the file embeds and that is not installed.
fn embedded_font_pages() -> Vec<u8> {
    let program =
        std::fs::read(vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSerif4-Regular.ttf")).unwrap();
    let hex: String = program.iter().map(|b| format!("{b:02x}")).collect();
    let n = first_extra(2);
    let resources = format!("/Font << /F1 {n} 0 R >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 40 Tm (WAVE) Tj ET") };
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Zyxwvu-Serif /FirstChar 65 /LastChar 90 /Widths [{}] /Encoding /WinAnsiEncoding \
         /FontDescriptor {} 0 R >>",
        ["500"; 26].join(" "),
        n + 1
    );
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+Zyxwvu-Serif /Flags 34 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 900 \
         /Descent -300 /CapHeight 660 /StemV 80 /FontFile2 {} 0 R >>",
        n + 2
    );
    let file = format!("<< /Length {} /Filter /ASCIIHexDecode >>\nstream\n{hex}>\nendstream", hex.len() + 1);
    pdf_with(&[page.clone(), page], &[&font, &descriptor, &file], None)
}

/// The type objects of the active document, and how many of them draw in a font of their file.
fn type_in_file_fonts(app: &VectorcraftApp) -> (usize, usize) {
    let mut drawn = 0;
    app.session.active().unwrap().doc.walk(|node| drawn += usize::from(matches!(&node.kind, NodeKind::Text(t) if t.file_fonts.is_some())));
    (type_objects(app), drawn)
}

/// OK reads the file with the font choice that the preview used, also when Use Fonts Embedded in Imported PDFs
/// changed since the dialog opened: for a page to place, and for pages to open at once or in the background. An
/// `embeddedFonts` that the place gives stays.
#[test]
fn ok_keeps_the_font_choice_of_the_preview() {
    let bytes = embedded_font_pages();
    for (given, at_open, used) in [(json!(null), true, true), (json!(null), false, false), (json!(true), false, true), (json!(false), true, false)] {
        let mut app = app();
        app.session.prefs.pdf_import_embedded_fonts = at_open;
        let place = json!({"link": false, "embeddedFonts": given});
        assert!(import_pdf::offer(&mut app, "two.pdf", &bytes, None, Some(&place)));
        app.session.prefs.pdf_import_embedded_fonts = !at_open;
        confirm(&mut app).unwrap();
        opened(&mut app);
        assert_eq!(type_in_file_fonts(&app), (1, usize::from(used)), "placed with {given}, at first {at_open}");
    }
    let open = |at_open: bool, path: Option<&str>| {
        let mut app = app();
        app.session.prefs.pdf_import_embedded_fonts = at_open;
        io::open_bytes(&mut app, "two.pdf", &bytes, path.map(String::from)).unwrap();
        // Linked pages show the fonts of their file whatever the choice is.
        if path.is_some() {
            set(&mut app, "linkPages", json!(false));
        }
        app.session.prefs.pdf_import_embedded_fonts = !at_open;
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        assert_eq!(type_in_file_fonts(&app), (2, if at_open { 2 } else { 0 }), "opened from {path:?}, at first {at_open}");
    };
    for at_open in [true, false] {
        open(at_open, None);
        crate::opening::tests::with_threads(|| open(at_open, Some("two.pdf")));
    }
}

/// A file that the dialog's path was set to had no preview: OK reads it with the preference as it is then.
#[test]
fn a_replacement_pdf_takes_the_font_preference_at_ok() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-other-fonts");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, text_pages(2)).unwrap();
    std::fs::write(&other, embedded_font_pages()).unwrap();
    for (place, at_ok) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut app = app_with_files();
        app.session.prefs.pdf_import_embedded_fonts = !at_ok;
        if place {
            crate::place::run_for_user(&mut app, &json!({"path": read, "link": false})).unwrap();
        } else {
            io::open_file(&mut app, &read, false).unwrap();
            set(&mut app, "linkPages", json!(false));
        }
        set(&mut app, "path", json!(other));
        app.session.prefs.pdf_import_embedded_fonts = at_ok;
        confirm(&mut app).unwrap();
        crate::opening::tests::open_ready(&mut app);
        opened(&mut app);
        let objects = if place { 1 } else { 2 };
        assert_eq!(type_in_file_fonts(&app), (objects, if at_ok { objects } else { 0 }), "place: {place}, at OK: {at_ok}");
    }
}

/// A file that takes the place of a locked one takes the font preference as it is when it is unlocked, unless the
/// place gives `embeddedFonts`. Its page is placed with that choice, at once or after its pages were shown.
#[test]
fn a_replacement_for_a_locked_pdf_takes_the_font_preference_when_unlocked() {
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-locked-other-fonts");
    let [read, other] = ["read.pdf", "other.pdf"].map(|name| dir.join(name).to_string_lossy().into_owned());
    std::fs::write(&read, two_pages(false, Some("first"))).unwrap();
    std::fs::write(&other, embedded_font_pages()).unwrap();
    for (given, at_unlock, used) in [(json!(null), true, true), (json!(null), false, false), (json!(true), false, true), (json!(false), true, false)]
    {
        for shows_pages in [true, false] {
            let case = format!("given {given}, at unlock {at_unlock}, shows pages: {shows_pages}");
            let mut app = app_with_files();
            app.session.prefs.pdf_import_embedded_fonts = !at_unlock;
            let place = json!({"path": read, "link": false, "showImportOptions": shows_pages, "embeddedFonts": given});
            crate::place::run_for_user(&mut app, &place).unwrap();
            assert_eq!(field(&app, "__locked"), true, "{case}");
            set(&mut app, "path", json!(other));
            app.session.prefs.pdf_import_embedded_fonts = at_unlock;
            confirm(&mut app).unwrap();
            assert_eq!(is_open(&app), shows_pages, "{case}");
            if shows_pages {
                app.session.prefs.pdf_import_embedded_fonts = !at_unlock;
                confirm(&mut app).unwrap();
            }
            opened(&mut app);
            assert_eq!(type_in_file_fonts(&app), (1, usize::from(used)), "{case}");
        }
    }
}

#[test]
fn embedded_ai_place_keeps_the_text_default_displayed_at_open() {
    for (displayed, later, expected) in [("outlines", "text", 0), ("text", "outlines", 1)] {
        let mut app = app();
        set_pdf_text(&mut app, displayed);
        app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
        assert!(import_pdf::offer(&mut app, "two.ai", &text_pages(2), None, Some(&json!({"link": false}))));
        assert_eq!(field(&app, "textAs"), displayed);
        app.session.prefs.pdf_text_as = later.into();
        confirm(&mut app).unwrap();
        opened(&mut app);
        assert_eq!(type_objects(&app), expected, "the displayed default still applies");
        assert_eq!(app.session.prefs.pdf_text_as, later);
    }
}

/// `file.place` run as a command (MCP, scripts) without the dialog takes the Import PDF Text As preference for
/// an embedded PDF with no `textAs`, as a place by the user does; a `textAs` given and a linked
/// place keep their own text.
#[test]
fn file_place_without_the_dialog_takes_the_pdf_text_preference() {
    let mut app = app();
    set_pdf_text(&mut app, "outlines");
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-text-at-once");
    let path = dir.join("two.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, text_pages(2)).unwrap();
    let embedded = json!({"path": path, "link": false, "showImportOptions": false});
    crate::place::run(&mut app, &embedded).unwrap();
    assert!(!is_open(&app), "no dialog");
    assert_eq!(type_objects(&app), 0, "the preference: outlines");

    let one = json!({"name": "one.pdf", "dataBase64": vectorcraft_format::base64_encode(&text_pages(1))});
    crate::place::run(&mut app, &one).unwrap();
    assert_eq!(type_objects(&app), 0, "one page from bytes: outlines");

    let mut given = embedded.clone();
    given["textAs"] = json!("text");
    crate::place::run(&mut app, &given).unwrap();
    assert_eq!(type_objects(&app), 1, "a textAs given is kept");

    crate::place::run(&mut app, &json!({"path": path, "showImportOptions": false})).unwrap();
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked: {:?}", placed.kind);

    // `file.place` reads an empty password as none, so the page stays linked.
    crate::place::run(&mut app, &json!({"path": path, "password": "", "showImportOptions": false})).unwrap();
    let st = app.session.active().unwrap();
    let placed = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "an empty password: linked: {:?}", placed.kind);

    set_pdf_text(&mut app, "text");
    crate::place::run(&mut app, &embedded).unwrap();
    assert_eq!(type_objects(&app), 2, "Editable: page 1's type object");
}

/// PDF bytes placed without a `name`, or under another extension, are a PDF by their content, as
/// `file.place` reads them, and take the Import PDF Text As preference; under a `.ai` name they are placed as
/// the file says.
#[test]
fn pdf_bytes_without_a_pdf_name_take_the_pdf_text_preference() {
    let mut app = app();
    set_pdf_text(&mut app, "outlines");
    let data = vectorcraft_format::base64_encode(&text_pages(1));
    crate::place::run(&mut app, &json!({"dataBase64": data, "showImportOptions": false})).unwrap();
    assert!(!is_open(&app), "no dialog");
    assert_eq!(type_objects(&app), 0, "unnamed bytes: outlines");

    crate::place::run(&mut app, &json!({"name": "page.bin", "dataBase64": data, "showImportOptions": false})).unwrap();
    assert_eq!(type_objects(&app), 0, "another extension: outlines");

    crate::place::run(&mut app, &json!({"name": "page.ai", "dataBase64": data, "showImportOptions": false})).unwrap();
    assert_eq!(type_objects(&app), 1, "a .ai file: its own text");
}

/// With Show Import Options off, an encrypted PDF placed with an empty `password` asks for its
/// password, as one placed without a `password` does.
#[test]
fn an_empty_password_asks_for_the_password_of_an_encrypted_pdf() {
    let mut app = app();
    let bytes = pdf(&[PdfPage::new(120.0, 60.0, "1 0 0 rg 0 0 20 20 re f")], Some("pw"));
    place(&mut app, &bytes, json!({"password": "", "showImportOptions": false})).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "__passwordOnly")), (json!(true), json!(true)));
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert!(!is_open(&app));
    let st = app.session.active().unwrap();
    let b = st.doc.node(st.selection.objects[0]).and_then(|n| n.geometric_bounds()).unwrap();
    assert!((b.width() - 120.0).abs() < 0.01, "placed once unlocked: {}", b.width());
}

/// `file.place` reads an empty or omitted `password` as none: a place from a path with Link on stays
/// linked with the Import PDF Text As preference at Outlines, and only a password that is given embeds it.
#[test]
fn an_empty_password_keeps_a_place_linked() {
    let mut app = app();
    set_pdf_text(&mut app, "outlines");
    let dir = vectorcraft_testkit::TempDir::new("import-pdf-empty-password");
    let path = dir.join("one.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, text_pages(1)).unwrap();
    // The preference goes as `textAsDefault`, which does not embed a linked page.
    let mut p = json!({"path": path, "password": ""});
    import_pdf::place_with_preferred_text_as(&app, &mut p);
    assert_eq!(p, json!({"path": path, "password": "", "textAsDefault": "outlines"}));
    let error = crate::place::run_for_user(&mut app, &json!({"path": path, "password": null})).unwrap_err();
    assert!(error.contains("`password`"), "{error}");
    for password in [json!(""), json!(null)] {
        let mut params = json!({"path": path});
        if !password.is_null() {
            params["password"] = password.clone();
        }
        crate::place::run_for_user(&mut app, &params).unwrap();
        opened(&mut app);
        let st = app.session.active().unwrap();
        let placed = st.doc.node(st.selection.objects[0]).unwrap();
        assert!(matches!(placed.kind, NodeKind::PlacedDocument(_)), "linked with password {password}: {:?}", placed.kind);
    }
}

/// A PDF saved with an editor's copy of its art opens and is placed as its params say, as a `.ai`
/// file is: the Import PDF Text As preference would open it from its PDF content instead. The Import PDF
/// dialog starts it from Editable, also once an encrypted one is unlocked, and keeps no choice for
/// it in the preference.
#[test]
fn a_pdf_with_an_editors_copy_of_its_art_does_not_take_the_pdf_text_preference() {
    let mut app = app();
    set_pdf_text(&mut app, "outlines");
    let two = text_pdf(2, true, None);
    // In the dialog it starts from Editable; OK opens its text as type and leaves the preference.
    assert!(import_pdf::offer(&mut app, "two.pdf", &two, None, None));
    assert_eq!((field(&app, "textAs"), field(&app, "__pdf")), (json!("text"), json!(false)));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 2, "its text as type");
    assert_eq!(app.session.prefs.pdf_text_as, "outlines", "the preference stays");
    // Placed without the dialog, the preference does not apply either.
    let one = text_pdf(1, true, None);
    crate::place::run(&mut app, &json!({"name": "one.pdf", "dataBase64": vectorcraft_format::base64_encode(&one)})).unwrap();
    assert_eq!(type_objects(&app), 3, "placed with its text as type");
    // Encrypted, the copy is found once the file is unlocked: the choice goes back to Editable.
    let locked = text_pdf(2, true, Some("pw"));
    assert!(import_pdf::offer(&mut app, "two.pdf", &locked, None, None));
    assert_eq!(field(&app, "textAs"), "outlines", "locked: not known yet");
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "textAs"), field(&app, "__pdf")), (json!(false), json!("text"), json!(false)));
    let id = dialog_id(&app).expect("an Import PDF dialog");
    assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx(&app), id)));
    app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
    assert!(import_pdf::offer(&mut app, "two.ai", &locked, None, None));
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert_eq!(field(&app, "textAs"), "text", "unlocked AI with editing data resets the choice");
    set(&mut app, "allPages", json!(false));
    set(&mut app, "range", json!("1"));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 1, "the displayed text default remains in force for the selected page");
    // A choice picked before the file is unlocked stays.
    set_pdf_text(&mut app, "text");
    assert!(import_pdf::offer(&mut app, "two.pdf", &locked, None, None));
    set(&mut app, "textAs", json!("outlines"));
    set(&mut app, "password", json!("pw"));
    confirm(&mut app).unwrap();
    assert_eq!((field(&app, "__locked"), field(&app, "textAs")), (json!(false), json!("outlines")));
}

/// A `textAsDefault` the params give is sent as it is: the Import PDF Text As preference does not replace
/// it, and one that isn't a choice reaches the command, which refuses it.
#[test]
fn a_text_as_default_given_is_not_replaced_by_the_preference() {
    let mut app = app();
    set_pdf_text(&mut app, "outlines");
    let one = text_pages(1);
    io::open_document(&mut app, "one.pdf", &one, None, &json!({"textAsDefault": "text"})).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 1, "an open's textAsDefault");
    let data = vectorcraft_format::base64_encode(&one);
    crate::place::run(&mut app, &json!({"name": "one.pdf", "dataBase64": data, "textAsDefault": "text"})).unwrap();
    assert_eq!(type_objects(&app), 2, "a place's textAsDefault");
    let e = crate::place::run(&mut app, &json!({"name": "one.pdf", "dataBase64": data, "textAsDefault": "glyphs"})).unwrap_err();
    assert!(e.contains("textAsDefault must be one of text, outlines"), "{e}");
    // A place that asks starts the Text choice from it, and does not keep it.
    place(&mut app, &text_pages(2), json!({"link": false, "textAsDefault": "text"})).unwrap();
    assert_eq!((field(&app, "textAs"), field(&app, "__textAsGiven")), (json!("text"), json!(false)));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 3, "page 1 placed with its text as type");
    assert_eq!(app.session.prefs.pdf_text_as, "outlines", "the preference stays");
    app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
    assert!(import_pdf::offer(&mut app, "two.ai", &text_pages(2), None, Some(&json!({"link": false, "textAsDefault": "outlines"}))));
    assert_eq!(field(&app, "textAs"), "outlines");
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 3, "AI placement honors its displayed default");
    assert!(import_pdf::offer(
        &mut app,
        "two.ai",
        &text_pages(2),
        None,
        Some(&json!({"link": false, "textAsDefault": "outlines", "textAsDefaultForAi": null}))
    ));
    assert_eq!(field(&app, "textAs"), "text", "null opts out just as the engine does");
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 4);
}

/// OK keeps the Text choice in the preference only when it was picked: a `textAs` a place gives
/// starts the choice, and is not kept.
#[test]
fn a_text_choice_a_place_gives_is_not_kept() {
    let mut app = app();
    place(&mut app, &text_pages(2), json!({"link": false, "textAs": "outlines"})).unwrap();
    assert_eq!((field(&app, "textAs"), field(&app, "__textAsPicked")), (json!("outlines"), json!(false)));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(type_objects(&app), 0, "placed as outlines");
    assert_eq!(app.session.prefs.pdf_text_as, "text", "a place's textAs is not kept");
    // Picked in the dialog, it is kept; setting the choice it already shows is not a pick.
    place(&mut app, &text_pages(2), json!({"link": false, "textAs": "text"})).unwrap();
    set(&mut app, "textAs", json!("text"));
    assert_eq!(field(&app, "__textAsPicked"), false);
    set(&mut app, "textAs", json!("outlines"));
    confirm(&mut app).unwrap();
    opened(&mut app);
    assert_eq!(app.session.prefs.pdf_text_as, "outlines");
}

/// With Show Import Options off, an encrypted PDF placed with an empty `password` asks for its
/// password, as one placed without `password` does; a password that is given goes to `file.place`.
#[test]
fn an_empty_password_still_asks_for_the_password() {
    let mut app = app();
    let bytes = pdf(&[PdfPage::new(120.0, 60.0, "1 0 0 rg 0 0 20 20 re f")], Some("pw"));
    let data = vectorcraft_format::base64_encode(&bytes);
    let close = |app: &VectorcraftApp| {
        let id = dialog_id(app).expect("an Import PDF dialog");
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx(app), id)));
        assert!(!is_open(app));
    };
    for password in [json!(""), json!(null)] {
        let p = json!({"name": "locked.pdf", "dataBase64": data, "password": password});
        assert!(import_pdf::offer_place_password(&mut app, &p), "asks with password {password}");
        assert_eq!((field(&app, "__locked"), field(&app, "__passwordOnly")), (json!(true), json!(true)));
        close(&app);
    }
    let p = json!({"name": "locked.pdf", "dataBase64": data, "password": "pw"});
    assert!(!import_pdf::offer_place_password(&mut app, &p), "a given password is placed with");
    assert!(!is_open(&app));
}

#[test]
fn an_invalid_password_refuses_place_without_a_dialog() {
    let mut app = app();
    let data = vectorcraft_format::base64_encode(&two_pages(false, None));
    let err = crate::place::run(&mut app, &json!({"name": "two.pdf", "dataBase64": data, "password": 42})).unwrap_err();
    assert!(err.contains("`password` must be a string"), "{err}");
    assert!(!app.modal_pending());
}

#[cfg(not(target_arch = "wasm32"))]
fn place_large_pdf_without_dialog(pages: usize, show_import_options: bool) {
    let dir = vectorcraft_testkit::TempDir::new("place-large-pdf");
    let path = dir.join("art.pdf");
    let pages = vec![PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"); pages];
    // An unused stream before the cross-reference table brings the file up to the excerpt reader's minimum size.
    let padding = " ".repeat(1 << 20);
    let stream = format!("<< /Length {} >>\nstream\n{padding}\nendstream", padding.len());
    let bytes = pdf_with(&pages, &[&stream], None);
    assert!(bytes.len() as u64 > crate::placing::MAX_HELD);
    std::fs::write(&path, bytes).unwrap();

    let mut app = app();
    app.services.read = Some(Box::new(|_| panic!("the dialog check reads only parts of the file")));
    app.services.open_source = Some(Box::new(|p| fileio::OpenFile::open(std::path::Path::new(p))));
    let p = json!({"path": path.to_string_lossy(), "link": false, "showImportOptions": show_import_options});
    crate::place::run_for_user(&mut app, &p).unwrap();
    assert!(!is_open(&app));
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_large_single_page_pdf_places_without_import_options() {
    place_large_pdf_without_dialog(1, true);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_large_unencrypted_pdf_places_without_a_password_dialog() {
    place_large_pdf_without_dialog(2, false);
}

/// A page number the Page field refuses when Tab leaves it goes back to the page shown before the edit, and OK places
/// that page.
#[test]
fn a_page_the_field_refuses_on_tab_places_the_page_it_restores() {
    use crate::tests::panel_harness::Panel;
    use egui::{Key, Modifiers};

    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1000.0, 800.0));
    place(&mut panel.app(), &three_pages(), json!({"at": [100, 120], "link": false})).unwrap();
    panel.frame();
    panel.click("Page");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("2");
    assert_eq!(field(&panel.app(), "page"), 2);
    panel.type_text("*");
    panel.key(Key::Tab, Modifiers::NONE);
    assert!(is_open(&panel.app()));
    assert_eq!(field(&panel.app(), "page"), 1, "the refused text restores the page from before the edit");
    panel.click("OK");
    panel.frame();
    assert!(!is_open(&panel.app()));
    let (_, bounds) = placed(&panel.app());
    assert_eq!((bounds.width(), bounds.height()), (100.0, 100.0), "the first page is placed");
}

/// Two multi-page PDFs picked together in File › Open ask for their pages one at a time: the second
/// file's Import PDF dialog opens once the first one's OK has opened it, and both files open (#11373).
#[test]
fn pdfs_picked_together_ask_for_their_pages_in_turn() {
    // The files exist on disk: the pages placed from them link to them, and a missing link would ask
    // a question of its own before the next file opens.
    let base = std::env::temp_dir().join(format!("vc-pdfs-picked-together-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let (one, two) = (base.join("one.pdf"), base.join("two.pdf"));
    std::fs::write(&one, three_pages()).unwrap();
    std::fs::write(&two, three_pages()).unwrap();
    let (one, two) = (one.to_string_lossy().into_owned(), two.to_string_lossy().into_owned());
    let mut app = app();
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let picker = crate::tests::picks::scripted(&mut app);
    crate::tests::picks::asks(&mut app, "file.open");
    picker.answer(&[&one, &two]);
    let ui = ctx(&app);
    crate::tests::picks::poll(&mut app, &ui);
    assert!(is_open(&app), "the first file asks for its pages");
    assert_eq!(app.opening.queued.len(), 1, "the second file waits for the first one's answer");
    confirm(&mut app).unwrap();
    crate::opening::poll(&mut app);
    assert!(is_open(&app), "the second file asks once the first opened");
    assert!(app.opening.queued.is_empty());
    confirm(&mut app).unwrap();
    let _ = std::fs::remove_dir_all(&base);
    // A PDF opens as a new, unsaved document named after its file.
    let titles: Vec<String> = app.session.documents().iter().map(|d| d.title()).collect();
    assert_eq!(titles.len(), 3, "{titles:?}");
    assert!(titles[1].starts_with("one") && titles[2].starts_with("two"), "{titles:?}");
}

/// The batch action remains reachable in Import PDF; its ordinary Cancel skips just this PDF.
#[test]
fn import_pdf_can_cancel_waiting_files_or_skip_only_the_current_file() {
    for action in ["batch", "import", "skip", "failure", "single", "place"] {
        let mut app = app();
        let mut drawing = vectorcraft_doc::Document::new(120.0, 80.0);
        drawing.title = "Later picked drawing".into();
        let later = vectorcraft_format::save(&drawing, false);
        let mut files = vec![("first.pdf".into(), Some(three_pages()))];
        if action != "single" {
            files.push(("later.vectorcraft".into(), Some(later)));
        }
        if action == "failure" {
            app.services.read = Some(Box::new(|_: &str| Err("cannot read".into())));
            files[1] = ("bad.vectorcraft".into(), None);
        }
        if action == "place" {
            place(&mut app, &three_pages(), json!({"link": false})).unwrap();
            files.remove(0);
        }
        if action == "import" {
            // The second file waits for the first one's dialog, not in the picker's batch.
            files.remove(1);
        }
        crate::opening::queue(&mut app, files);
        if action == "import" {
            io::open_bytes(&mut app, "second.pdf", &three_pages(), None).unwrap();
            assert_eq!(app.import_opens.len(), 1);
        }
        let mut fonts = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut fonts, true) {
                    crate::testing::install(ui.ctx());
                    return;
                }
                app.dialogs().unwrap().with(|host| host.run(ui));
                super::import_pdf::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        assert_eq!(crate::menus::enabled(h.state(), "file.cancelOpen"), action != "single");
        if matches!(action, "single" | "place") {
            assert!(h.query_by_label("Cancel Opening").is_none(), "a single open or a place has no batch action");
        } else if matches!(action, "batch" | "import") {
            h.get_by_label("Cancel Opening").focus();
            h.run_steps(2);
            assert!(h.get_by_label("Cancel Opening").accesskit_node().is_focused());
            h.get_by_label("Cancel Opening").click_accesskit();
        } else {
            h.get_by_label("Cancel").click();
        }
        h.run_steps(4);
        if matches!(action, "single" | "place") {
            continue;
        }
        assert!(!is_open(h.state()));
        crate::opening::poll(h.state_mut());
        assert!(h.state().opening.queued.is_empty());
        if action == "skip" {
            assert_eq!(h.state().session.doc().unwrap().title(), "Later picked drawing");
        } else {
            assert_eq!(h.state().session.documents().len(), 1, "no additional document opened");
            assert_eq!(crate::dialogs::confirm::open_message(h.state()).is_some(), action == "failure");
        }
        assert!(!crate::menus::enabled(h.state(), "file.cancelOpen"));
    }
}

/// Cancel Opening in a later file's dialog leaves the file confirmed before it to open.
#[test]
fn cancel_opening_keeps_the_file_confirmed_before() {
    crate::opening::tests::with_threads(|| {
        let mut app = app();
        for path in ["/art/one.pdf", "/art/two.pdf", "/art/three.pdf"] {
            io::open_bytes(&mut app, path, &three_pages(), Some(path.into())).unwrap();
        }
        confirm(&mut app).unwrap();
        super::import_opens::open_next(&mut app);
        assert_eq!(field(&app, "name"), "/art/two.pdf");
        let mut fonts = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut fonts, true) {
                    crate::testing::install(ui.ctx());
                    return;
                }
                app.dialogs().unwrap().with(|host| host.run(ui));
                super::import_pdf::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        h.get_by_label("Cancel Opening").click_accesskit();
        h.run_steps(4);
        let app = h.state();
        assert!(!is_open(app) && app.import_opens.is_empty(), "the later files are dropped");
        let reads: Vec<_> = app.opening.pending.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(reads, ["/art/one.pdf"]);
    });
}

/// Both password and page questions keep batch cancellation separate from skipping one file.
#[test]
fn protected_pdf_batch_actions_work_before_and_after_unlocking() {
    for action in ["cancel", "skip", "wrong", "unlock", "single"] {
        let mut app = app();
        let before = app.session.documents().len();
        let protected = pdf(&[PdfPage::new(100.0, 100.0, ""), PdfPage::new(200.0, 100.0, "")], Some("pw"));
        let mut files = vec![("protected.pdf".into(), Some(protected))];
        if action != "single" {
            let mut drawing = vectorcraft_doc::Document::new(120.0, 80.0);
            drawing.title = "Later picked drawing".into();
            files.push(("later.vectorcraft".into(), Some(vectorcraft_format::save(&drawing, false))));
        }
        crate::opening::queue(&mut app, files);
        let original_password = field(&app, "password");
        assert!(try_set(&app, "password", json!(42)).is_err());
        assert_eq!(field(&app, "password"), original_password, "an invalid field edit keeps the password");
        let mut fonts = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut fonts, true) {
                    crate::testing::install(ui.ctx());
                    return;
                }
                app.dialogs().unwrap().with(|host| host.run(ui));
                super::import_pdf::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(4);
        assert_eq!(field(h.state(), "__locked"), true);
        if action == "single" {
            assert!(h.query_by_label("Cancel Opening").is_none());
        } else {
            assert!(h.query_by_label("Cancel Opening").is_some(), "the password question offers batch cancellation");
        }
        if matches!(action, "wrong" | "unlock") {
            h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Password").focus();
            h.run_steps(2);
            assert!(h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Password").accesskit_node().is_focused());
            h.input_mut().events.push(egui::Event::Text((if action == "wrong" { "bad" } else { "pw" }).into()));
            h.run_steps(2);
            assert_eq!(field(h.state(), "password"), original_password, "typing does not publish an unsubmitted password");
            h.get_by_label("Open").click();
            h.run_steps(4);
            assert_eq!(field(h.state(), "__locked"), action == "wrong");
            assert_eq!(h.state().session.documents().len(), before, "unlocking asks for pages before opening the file");
            assert!(!h.state().opening.queued.is_empty(), "the next file still waits");
        }
        if matches!(action, "skip" | "single") {
            h.get_by_label("Cancel").click();
        } else {
            h.get_by_label("Cancel Opening").focus();
            h.run_steps(2);
            h.get_by_label("Cancel Opening").click_accesskit();
        }
        h.run_steps(4);
        assert!(!is_open(h.state()));
        crate::opening::poll(h.state_mut());
        assert!(h.state().opening.queued.is_empty());
        assert_eq!(h.state().session.documents().len(), before + usize::from(action == "skip"));
        if action == "skip" {
            assert_eq!(h.state().session.doc().unwrap().title(), "Later picked drawing");
        }
    }
}
