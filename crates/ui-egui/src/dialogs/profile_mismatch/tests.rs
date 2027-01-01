use craft::ui::dialog::{DialogHost, StackDialog};
use vectorcraft_engine::Session;

use super::*;

/// An app with a window host, so questions can open.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.adopt_context(&crate::testing::ui_context());
    app
}

fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window host").with(f)
}

/// The frame's dialog pumps, then the paste waiting on a question that was answered, as the frame's tick runs it.
fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    crate::dialogs::host::pump(app, &ctx);
    crate::placing::settle_swatch_paste(app);
}

fn is_open<D: StackDialog>(app: &VectorcraftApp) -> bool {
    host(app, |h| h.is_open::<D>())
}

#[test]
fn a_mismatching_ai_open_asks_which_artwork_to_use_or_cancels() {
    use vectorcraft_testkit::ai;

    // Two non-overlapping rectangles authored for this test, one in each part of the file.
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(8.0, 8.0, 95.0, 92.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Editable artwork", &art));
    let bytes = ai::ai(data.as_bytes(), "1 0 0 rg 105 8 87 84 re f");
    let mut app = app();
    let initial = app.session.documents().len();
    let id = dialog_id(EDITING_DATA_KIND);
    let ask = |app: &mut VectorcraftApp, name: &str| {
        let result = crate::io::open_document(app, name, &bytes, None, &json!({})).unwrap();
        assert_eq!(result["dialog"], EDITING_DATA_KIND);
        result
    };
    let before = vectorcraft_pdf::imports_of(&bytes);
    ask(&mut app, "first.ai");
    assert_eq!(ask(&mut app, "keep-pdf.ai")["queued"], true);
    assert_eq!(ask(&mut app, "cancel.ai")["queued"], true);
    assert_eq!(top_id(&app), id);
    assert_eq!(fields(&app, id)["source"], "pdf");
    assert_eq!(vectorcraft_pdf::imports_of(&bytes) - before, 3, "one import per open while choices are pending");

    answer_cancel(&mut app, id);
    assert!(answer_ok(&mut app, id));
    answer_cancel(&mut app, id);
    assert_eq!(app.session.documents().len(), initial + 1);
    assert_eq!(app.session.doc().unwrap().doc.title, "keep-pdf.ai");
    assert_eq!(vectorcraft_pdf::imports_of(&bytes) - before, 3, "keeping PDF and canceling do not import again");

    ask(&mut app, "editable.ai");
    set_field(&app, id, "source", json!("editable")).unwrap();
    assert!(answer_ok(&mut app, id));
    let document = &app.session.doc().unwrap().doc;
    assert!(document.layers.iter().any(|layer| layer.name.as_deref() == Some("Editable artwork")));
}

/// The id of the open dialog of type `D`.
fn open_id<D: StackDialog>(app: &VectorcraftApp) -> DialogId {
    host(app, |h| h.get::<D>().map(|d| d.id())).expect("the dialog is open")
}

/// The id of the dialog on top of the stack.
fn top_id(app: &VectorcraftApp) -> DialogId {
    host(app, |h| h.open_dialogs().last().map(|d| d.id)).expect("a dialog is open")
}

/// The fields of the open dialog `id`, whatever its type.
fn fields(app: &VectorcraftApp, id: DialogId) -> Value {
    host(app, |h| h.open_dialogs().into_iter().find(|d| d.id == id).and_then(|d| d.fields)).expect("the dialog is open with fields")
}

fn set_field(app: &VectorcraftApp, id: DialogId, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().expect("a window context");
    host(app, |h| h.set_json_field(&ctx, id, field, value))
}

/// OK on the dialog `id`, then the frame's pump.
fn answer_ok(app: &mut VectorcraftApp, id: DialogId) -> bool {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let done = host(app, |h| h.confirm_by_id(&ctx, id));
    pump(app);
    done
}

/// Cancel on the dialog `id`, then the frame's pump.
fn answer_cancel(app: &mut VectorcraftApp, id: DialogId) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    host(app, |h| h.cancel_by_id(&ctx, id));
    pump(app);
}

fn paste_id_open() -> DialogId {
    dialog_id(PASTE_KIND)
}

/// The native file of a document with a blue rectangle, assigned `rgb` (none: untagged).
fn file(rgb: Option<&str>) -> Vec<u8> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#3366cc"})).unwrap();
    if let Some(p) = rgb {
        s.execute("edit.assignProfile", &json!({ "rgb": p })).unwrap();
    }
    let r = s.execute("document.serialize", &json!({})).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

fn rgb_profile(app: &VectorcraftApp) -> Option<String> {
    vectorcraft_engine::cmd::colormgmt::doc_profiles(&app.session.doc().unwrap().doc).0
}

/// OK on the open question, run by `confirm`, opens one document, installed with `roots`.
fn confirm_opens_one_under(
    app: &mut VectorcraftApp,
    roots: Option<&std::sync::Arc<vectorcraft_engine::file_access::AutomationRoots>>,
    confirm: impl FnOnce(&mut VectorcraftApp),
) {
    let docs = app.session.documents().len();
    confirm(app);
    assert_eq!(app.session.documents().len(), docs + 1);
    let opened = &app.session.documents()[app.session.active_index().unwrap()];
    assert_eq!(opened.opened_by.as_ref().map(|o| o.describe()), roots.map(|o| o.describe()));
}

/// An open asked under automation roots finishes under them, though OK is pressed outside them: its
/// linked files are read, and the document is installed, with the roots of the open. `tagged` asks
/// with the settings in force.
fn open_asked_under_roots(app: &mut VectorcraftApp, tagged: &[u8]) {
    use vectorcraft_engine::file_access;
    let dir = crate::tests_folder::Folder::new("profile-mismatch-scope");
    let roots = file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
    let r = file_access::confine(roots.as_ref(), || crate::io::open_bytes(app, "tagged.vectorcraft", tagged, None)).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }));
    assert!(file_access::current().is_none(), "OK is pressed outside the roots");
    let id = open_id::<ProfileMismatchDialog>(app);
    confirm_opens_one_under(app, roots.as_ref(), |app| {
        answer_ok(app, id);
    });
}

/// An open asked outside automation roots and confirmed by a caller under them finishes under that
/// caller's roots: the document is installed with them. `tagged` asks with the settings in force.
fn open_confirmed_under_roots(app: &mut VectorcraftApp, tagged: &[u8]) {
    use vectorcraft_engine::file_access;
    let dir = crate::tests_folder::Folder::new("profile-mismatch-confirm-scope");
    let roots = file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
    let r = crate::io::open_bytes(app, "tagged.vectorcraft", tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }));
    let id = open_id::<ProfileMismatchDialog>(app);
    confirm_opens_one_under(app, roots.as_ref(), |app| {
        file_access::confine(roots.as_ref(), || answer_ok(app, id));
    });
}

/// A PNG of one color, 8 × 8.
fn png(rgb: [u8; 3]) -> Vec<u8> {
    let [r, g, b] = rgb;
    let layout = (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8);
    let img = craft_image_codecs::Image::from_raw(8, 8, layout.0, layout.1, [r, g, b, 255].repeat(64)).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The bytes of the only image of the document in front, a PNG, and whether it has an ICC profile.
fn only_png(app: &VectorcraftApp) -> (Vec<u8>, bool) {
    use image::ImageDecoder as _;
    let images = &app.session.doc().unwrap().doc.images;
    assert_eq!(images.len(), 1);
    let bytes = images.values().next().unwrap().bytes.to_vec();
    let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
    let tagged = decoder.icc_profile().unwrap().is_some();
    (bytes, tagged)
}

/// An image file asks about the profile it embeds: the question starts on what the policy does with
/// it, Cancel opens nothing, and OK opens the image as chosen, for that file only. One that embeds
/// the working space opens at once. The box for a mismatch is on, the RGB policy is Convert to
/// Working Space, and the working space is sRGB.
fn an_image_file_asks_about_the_profile_it_embeds(app: &mut VectorcraftApp) {
    use image::ImageEncoder as _;
    let tagged = |name: &str| {
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(cms::icc_bytes(name).unwrap().to_vec()).unwrap();
        image::RgbImage::from_pixel(8, 8, image::Rgb([100, 160, 100])).write_with_encoder(encoder).unwrap();
        png
    };
    let wide = tagged(cms::WIDE_GAMUT_RGB);
    let docs = app.session.documents().len();
    let ask = |app: &mut VectorcraftApp| {
        let r = crate::io::open_bytes(app, "wide.png", &wide, None).unwrap();
        assert_eq!(r, json!({ "dialog": OPEN_KIND }));
        let id = open_id::<ProfileMismatchDialog>(app);
        assert_eq!(fields(app, id)["action"], "convertToWorking", "the policy's choice comes first");
        id
    };
    let id = ask(app);
    answer_cancel(app, id);
    assert!(app.pending_profile_open.is_none() && !is_open::<ProfileMismatchDialog>(app));
    assert_eq!(app.session.documents().len(), docs, "Cancel opens nothing");

    let id = ask(app);
    set_field(app, id, "action", json!("useEmbedded")).unwrap();
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 1);
    assert!(only_png(app).0 == wide, "kept as the file has it, though the policy converts");

    let id = ask(app);
    set_field(app, id, "action", json!("discard")).unwrap();
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 2);
    let (discarded, has_profile) = only_png(app);
    assert!(!has_profile && discarded != wide, "opened without its profile");

    let r = crate::io::open_bytes(app, "own.png", &tagged(cms::SRGB), None).unwrap();
    assert!(r.get("index").is_some() && !is_open::<ProfileMismatchDialog>(app), "nothing to ask: {r}");
    assert_eq!(app.session.documents().len(), docs + 3);
}

/// An image file without a profile asks about that, and the profile it is assigned goes to the
/// document and to the image. The box for a missing profile is on, and the RGB policy is Preserve
/// Embedded Profiles.
fn an_image_file_without_a_profile_asks_about_it(app: &mut VectorcraftApp) {
    let docs = app.session.documents().len();
    let r = crate::io::open_bytes(app, "plain.png", &png([100, 160, 100]), None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }));
    let id = open_id::<ProfileMismatchDialog>(app);
    assert_eq!(fields(app, id)["action"], "leaveAsIs");
    set_field(app, id, "action", json!("assignProfile")).unwrap();
    set_field(app, id, "profile", json!(cms::canonical_name(cms::DISPLAY_P3))).unwrap();
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 1);
    assert_eq!(rgb_profile(app).as_deref(), Some(cms::DISPLAY_P3));
    assert!(only_png(app).1, "the image has the profile too");
}

/// The options of Text Import Options are remembered once the text file has opened: not when the question
/// about its missing profile is canceled, for a file held in memory and for a larger one left on disk. The box
/// for a missing profile is on.
fn text_options_are_remembered_once_the_question_is_answered() {
    use crate::dialogs::text_import::{KIND, test_support as text};

    let folder = vectorcraft_testkit::TempDir::new("text-options-after-question");
    let app = &mut app();
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.services.open_source = Some(Box::new(|p| vectorcraft_doc::source::OpenFile::open(std::path::Path::new(p))));
    for (name, len) in [("small.txt", 5), ("large.txt", crate::placing::MAX_HELD as usize + 1)] {
        let path = folder.join(name);
        std::fs::write(&path, "words\n".repeat(len / 6 + 1)).unwrap();
        let last = json!({ "removeLineReturns": false });
        app.ui.text_import = last.clone();
        for answered in [false, true] {
            let docs = app.session.documents().len();
            crate::io::open_file(app, &path.to_string_lossy(), false).unwrap();
            text::set(app, KIND, "removeLineReturns", json!(true));
            text::confirm(app, KIND).unwrap();
            pump(app);
            let id = open_id::<ProfileMismatchDialog>(app);
            assert_eq!(app.ui.text_import, last, "{name}: still asking");
            if answered {
                answer_ok(app, id);
                assert_eq!(app.ui.text_import["removeLineReturns"], true, "{name}");
            } else {
                answer_cancel(app, id);
                assert_eq!(app.ui.text_import, last, "{name}: canceled");
            }
            assert_eq!(app.session.documents().len(), docs + usize::from(answered), "{name}");
        }
    }
}

/// The linked files of a document asked about under automation roots, and confirmed outside them,
/// are read under those roots, apart from where the document is installed: of two linked files
/// changed since the save, the one inside the roots updates, and the one outside keeps the picture
/// the document holds. The Ask When Opening box for a mismatch is on.
fn links_read_under_the_roots_of_the_open(app: &mut VectorcraftApp) {
    use vectorcraft_engine::file_access;
    let dir = crate::tests_folder::Folder::new("profile-mismatch-links");
    let (inside, outside) = (dir.join("inside"), dir.join("outside"));
    let (a, b) = (inside.join("in.png"), outside.join("out.png"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for p in [&a, &b] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, png([200, 40, 40])).unwrap();
        s.execute("file.place", &json!({"path": p.to_str().unwrap(), "at": [50, 50]})).unwrap();
    }
    s.execute("edit.assignProfile", &json!({ "rgb": cms::WIDE_GAMUT_RGB })).unwrap();
    let r = s.execute("document.serialize", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    // The profiles in use are the process's: back to the working spaces.
    s.execute("edit.assignProfile", &json!({ "rgb": null })).unwrap();
    for p in [&a, &b] {
        let stamp = std::fs::metadata(p).unwrap().modified().unwrap();
        std::fs::write(p, png([40, 40, 200])).unwrap();
        // Link stamps use milliseconds: the new file is dated 2 s later.
        let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(2));
        std::fs::OpenOptions::new().write(true).open(p).unwrap().set_times(later).unwrap();
    }
    let update = std::mem::replace(&mut app.session.prefs.update_links, "automatically".into());
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    let r = file_access::confine(roots.as_ref(), || crate::io::open_bytes(app, "linked.vectorcraft", &bytes, None)).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }));
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    app.session.prefs.update_links = update;
    let list = app.session.execute("links.list", &json!({})).unwrap();
    let status = |name: &str| list["links"].as_array().and_then(|rows| rows.iter().find(|r| r["name"] == name)).map(|r| r["status"].clone());
    assert_eq!(status("out.png"), Some(json!("modified")), "the link outside the roots keeps its picture: {list}");
    assert_ne!(status("in.png"), Some(json!("modified")), "the link inside the roots updated: {list}");
    // A question about the link outside the roots is not part of this check.
    let open: Vec<DialogId> = host(app, |h| h.open_dialogs().into_iter().map(|d| d.id).collect());
    for id in open {
        answer_cancel(app, id);
    }
}

/// A file read while another one's question is open waits and asks its own question in turn, and
/// each opens only after its own answer: Cancel on the first leaves it closed and asks about the
/// second. `tagged` asks with the settings in force.
fn files_opened_together_ask_in_turn(app: &mut VectorcraftApp, tagged: &[u8]) {
    let docs = app.session.documents().len();
    assert_eq!(crate::io::open_bytes(app, "first.vectorcraft", tagged, None).unwrap(), json!({ "dialog": OPEN_KIND }));
    let r = crate::io::open_bytes(app, "second.vectorcraft", tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND, "queued": true }));
    assert_eq!(app.queued_profile_opens.len(), 1);
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_cancel(app, id);
    assert!(is_open::<ProfileMismatchDialog>(app) && app.pending_profile_open.is_some(), "the second asks");
    assert!(app.queued_profile_opens.is_empty());
    assert_eq!(app.session.documents().len(), docs, "neither is open");
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 1);
    assert!(!is_open::<ProfileMismatchDialog>(app) && app.pending_profile_open.is_none());
}

/// A file opened while another dialog is open (a message here) waits for it to close and then asks
/// its question; the other dialog stays. `tagged` asks with the settings in force.
fn a_question_waits_for_an_open_dialog(app: &mut VectorcraftApp, tagged: &[u8]) {
    let docs = app.session.documents().len();
    crate::dialogs::confirm::tell(app, "Waiting", "");
    let r = crate::io::open_bytes(app, "tagged.vectorcraft", tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND, "queued": true }));
    assert!(is_open::<crate::dialogs::confirm::Message>(app), "the message stays");
    assert!(!is_open::<ProfileMismatchDialog>(app) && app.pending_profile_open.is_none());
    let id = open_id::<crate::dialogs::confirm::Message>(app);
    answer_cancel(app, id);
    assert!(is_open::<ProfileMismatchDialog>(app) && app.pending_profile_open.is_some(), "then it asks");
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 1);
}

/// File › Open of a file that waits for its profile question, the one asked or one queued behind
/// another dialog, does not read it again: no second question is queued, and one answer opens one
/// document. `tagged` asks with the settings in force.
fn a_file_waiting_for_its_question_is_not_read_again(app: &mut VectorcraftApp, tagged: &[u8]) {
    let dir = crate::tests_folder::Folder::new("profile-mismatch-reopen");
    let path = dir.file("waiting.vectorcraft", tagged);
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = reads.clone();
    app.services.read = Some(Box::new(move |path| {
        count.set(count.get() + 1);
        std::fs::read(path).map_err(|e| e.to_string())
    }));
    let docs = app.session.documents().len();
    assert_eq!(crate::io::open_path(app, &path).unwrap(), json!({ "dialog": OPEN_KIND }));
    let id = open_id::<ProfileMismatchDialog>(app);
    set_field(app, id, "action", json!("useEmbedded")).unwrap();
    let replacement = vectorcraft_format::save(&vectorcraft_doc::Document::new(15.0, 15.0), false);
    assert_ne!(replacement.len(), tagged.len());
    std::fs::write(&path, replacement).unwrap();
    assert_eq!(crate::io::open_path(app, &path).unwrap(), Value::Null, "the asked file is not read again");
    assert_eq!(reads.get(), 1);
    assert_eq!(fields(app, id)["action"], "useEmbedded");
    assert!(app.queued_profile_opens.is_empty(), "no second question");
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs + 1);
    assert_eq!(app.session.doc().unwrap().doc.artboards[0].rect.width(), 100.0);
    assert_eq!(rgb_profile(app).as_deref(), Some(cms::WIDE_GAMUT_RGB));
    // Closed, so the next open reads the file again instead of bringing its tab to the front.
    app.session.execute("file.close", &json!({})).unwrap();
    app.sync_views();
    std::fs::write(&path, tagged).unwrap();

    crate::dialogs::confirm::tell(app, "Waiting", "");
    assert_eq!(crate::io::open_path(app, &path).unwrap(), json!({ "dialog": OPEN_KIND, "queued": true }));
    assert_eq!(crate::io::open_path(app, &path).unwrap(), Value::Null, "the queued file is not read again");
    assert_eq!(app.queued_profile_opens.len(), 1, "one question waits");
    let id = open_id::<crate::dialogs::confirm::Message>(app);
    answer_cancel(app, id);
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert!(!is_open::<ProfileMismatchDialog>(app) && app.queued_profile_opens.is_empty(), "nothing else asks");
    assert_eq!(app.session.documents().len(), docs + 1);
}

/// A file that changed while it was read is read again and asks about its profile. The read from before goes on when the
/// file can't be opened after the answer, and stops once it has opened or the question is canceled. This holds for a read
/// on a job and for one at once, for a question that waits behind another dialog, and when the rest of the read goes on in
/// a job. `tagged` asks with the settings in force.
#[cfg(unix)]
fn the_read_from_before_waits_for_the_answer_about_the_new_file(tagged: &[u8]) {
    use vectorcraft_engine::file_access::{self, AutomationRoots};

    use crate::opening::tests::{open_ready, with_threads};
    use crate::tests::picks::{cancel_dialog, open_dialogs};

    let before = vectorcraft_format::save(&vectorcraft_doc::Document::new(15.0, 15.0), false);
    for (read, then, widths) in [
        ("on a job", "fails", vec![15.0]),
        ("on a job, the rest too", "fails", vec![15.0]),
        ("at once", "fails", vec![15.0]),
        ("at once behind a message", "fails", vec![15.0]),
        ("on a job", "opens", vec![100.0]),
        ("on a job, the rest too", "opens", vec![100.0]),
        ("on a job", "is canceled", vec![]),
    ] {
        let dir = crate::tests_folder::Folder::new("profile-mismatch-replaced");
        let sub = dir.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let path = dir.file("Poster.vectorcraft", &before);
        let again = dir.join("sub/../Poster.vectorcraft").to_string_lossy().into_owned();
        let roots = AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
        let mut app = app();
        app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
        let docs = app.session.documents().len();
        let on_job = read.starts_with("on a job");
        file_access::confine(roots.as_ref(), || {
            assert_eq!(crate::io::open_file(&mut app, &path, true).unwrap()["background"], true);
            std::fs::write(&path, tagged).unwrap();
            if read == "at once behind a message" {
                crate::dialogs::confirm::tell(&mut app, "Waiting", "");
            }
            let asked = crate::io::open_file(&mut app, &again, on_job).unwrap();
            assert_eq!(asked["background"] == true, on_job, "{read}: {asked}");
        });
        if on_job {
            open_ready(&mut app);
        } else if read == "at once behind a message" {
            assert_eq!(app.queued_profile_opens.len(), 1);
            let id = open_id::<crate::dialogs::confirm::Message>(&app);
            answer_cancel(&mut app, id);
        }
        assert!(app.pending_profile_open.is_some() && app.opening.pending.is_empty(), "{read}: only the question is left");

        if then == "fails" {
            std::fs::remove_dir(&sub).unwrap();
        }
        let mut answer = || {
            let id = open_id::<ProfileMismatchDialog>(&app);
            if then == "is canceled" {
                answer_cancel(&mut app, id);
            } else {
                assert!(answer_ok(&mut app, id));
            }
            // The rest of the new read, then the one from before, once the message about the failure is closed.
            for _ in 0..2 {
                if let Some(message) = open_dialogs(&app).pop() {
                    assert_eq!(then, "fails", "{read}");
                    cancel_dialog(&mut app, message.id);
                }
                open_ready(&mut app);
            }
        };
        if read == "on a job, the rest too" {
            with_threads(answer)
        } else {
            answer()
        }
        let opened: Vec<_> = app.session.documents()[docs..].iter().map(|st| st.doc.artboards[0].rect.width()).collect();
        assert_eq!(opened, widths, "{read}, the new file {then}");
        assert!(app.opening.pending.is_empty(), "{read}, the new file {then}");
    }
}

/// A file read off the UI thread waits for another file's question, and Color Settings change so
/// that it has none any more: once the first question closes, the rest of its read is done off the
/// UI thread too, and it opens when that is done. `tagged` asks with the settings in force, which
/// Ask When Opening for a mismatch is one of.
fn a_background_open_whose_question_is_gone_finishes_off_the_ui_thread(app: &mut VectorcraftApp, tagged: &[u8]) {
    let docs = app.session.documents().len();
    assert_eq!(crate::io::open_bytes(app, "first.vectorcraft", tagged, None).unwrap(), json!({ "dialog": OPEN_KIND }));
    let path = "/tmp/background.vectorcraft".to_string();
    let file = fileio::read_for_open_asking("background.vectorcraft", tagged, Some(path.clone()), &json!({}), false, false, true).unwrap();
    assert!(file.read_left());
    let before = std::mem::replace(&mut app.session.prefs.pdf_text_as, "text".into());
    let r = open_or_ask_then(
        app,
        file,
        Some(path.clone()),
        OpenRead::Background { hidden: false },
        Some(Box::new(|app| app.session.prefs.pdf_text_as = "outlines".into())),
    )
    .unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND, "queued": true }));
    app.run("edit.colorSettings", json!({"askMismatchOpen": false})).unwrap();
    let id = open_id::<ProfileMismatchDialog>(app);
    crate::opening::tests::with_threads(|| {
        answer_cancel(app, id);
        assert!(app.queued_profile_opens.is_empty());
        assert_eq!(app.opening.pending.len(), 1, "read off the UI thread");
        assert!(crate::opening::any_shown(app));
        assert_eq!(app.session.documents().len(), docs, "not open before its read is done");
        assert_eq!(app.session.prefs.pdf_text_as, "text", "the queued completion still waits");
        crate::opening::tests::open_ready(app);
        assert_eq!(app.session.prefs.pdf_text_as, "outlines", "the queued completion runs after opening");
    });
    assert_eq!(app.session.documents().len(), docs + 1);
    assert_eq!(app.ui.recent_files.first(), Some(&path));
    app.run("edit.colorSettings", json!({"askMismatchOpen": true})).unwrap();
    app.session.prefs.pdf_text_as = before;
}

/// A profile question deferred behind progress holds the next file until its answer is
/// consumed, even with an independent read pending. Cancel and a policy change release it too;
/// a later failed read keeps its message.
fn files_picked_together_wait_for_deferred_profile_questions(app: &mut VectorcraftApp, tagged: &[u8]) {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    for outcome in ["confirm", "cancel", "policy"] {
        let tagged = tagged.to_vec();
        let pdf = pdf(&[PdfPage::new(100.0, 100.0, ""), PdfPage::new(200.0, 100.0, "")], None);
        let reader = app.services.read.replace(Box::new(move |path: &str| {
            if path.ends_with("bad.vectorcraft") {
                Err("read failed".into())
            } else {
                Ok(if path.ends_with(".pdf") { pdf.clone() } else { tagged.clone() })
            }
        }));
        crate::opening::tests::with_threads(|| {
            let before = app.session.documents().len();
            let paths = [format!("/art/deferred-{outcome}.vectorcraft"), "/art/bad.vectorcraft".into(), "/art/next.pdf".into()];
            crate::opening::queue(app, paths.map(|p| (p, None)));
            // A file of its own each time: a read of one that is open brings its tab to the front.
            crate::opening::start(app, &format!("/art/independent-{outcome}.vectorcraft"), file(None));
            // Both reads can show progress, so the delay cannot hide the independent one.
            for pending in &mut app.opening.pending {
                pending.started -= 2.0 * crate::export_progress::DELAY;
            }
            let ctx = app.ui_ctx.clone().unwrap();
            for _ in 0..2 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::export_progress::show(app, ui));
                out.textures_delta.clear();
            }
            assert!(app.any_dialog_open() && !app.asking_dialog_open(), "progress alone is visible");
            crate::opening::tests::open_ready(app);
            assert_eq!(app.queued_profile_opens.len(), 1, "the profile question waits behind progress");
            assert_eq!(app.opening.queued.len(), 2, "later files wait for the deferred question");
            assert!(crate::dialogs::confirm::open_message(app).is_none());
            assert_eq!(app.opening.pending.len(), 1, "the independent read still waits");
            // The deferred question must supersede progress even with another read pending.
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::export_progress::show(app, ui));
            out.textures_delta.clear();
            if outcome == "policy" {
                app.run("edit.colorSettings", json!({"askMismatchOpen": false})).unwrap();
            }
            pump(app);
            if outcome != "policy" {
                let id = open_id::<ProfileMismatchDialog>(app);
                if outcome == "cancel" {
                    host(app, |h| h.cancel_by_id(&ctx, id));
                } else {
                    assert!(host(app, |h| h.confirm_by_id(&ctx, id)));
                }
                crate::opening::poll(app);
                assert_eq!(app.opening.queued.len(), 2, "the closed question still waits for its answer to be consumed");
                pump(app);
            }
            crate::opening::tests::open_ready(app);
            assert_eq!(app.session.documents().len(), before + 1 + usize::from(outcome != "cancel"));
            assert_eq!(crate::dialogs::confirm::open_message(app), Some(("Can't open “bad.vectorcraft”.".into(), "read failed".into())));
            assert_eq!(app.opening.queued.len(), 1, "the failed read's message holds the PDF");
            let id = open_id::<crate::dialogs::confirm::Message>(app);
            answer_cancel(app, id);
            crate::opening::poll(app);
            assert!(is_open::<crate::dialogs::import_pdf::ImportPdfDialog>(app), "the PDF asks after the profile and error are settled");
            let id = open_id::<crate::dialogs::import_pdf::ImportPdfDialog>(app);
            answer_cancel(app, id);
            assert!(app.opening.queued.is_empty());
        });
        app.services.read = reader;
        app.run("edit.colorSettings", json!({"askMismatchOpen": true})).unwrap();
    }
}

fn files_picked_together_keep_background_visibility_through_profile_confirmation(app: &mut VectorcraftApp, tagged: &[u8]) {
    let plain = file(None);
    let tagged = tagged.to_vec();
    let reader = app
        .services
        .read
        .replace(Box::new(move |path: &str| Ok(if path.ends_with("profile-tagged.vectorcraft") { tagged.clone() } else { plain.clone() })));
    crate::opening::tests::with_threads(|| {
        let before = app.session.documents().len();
        let paths = ["/art/profile-plain.vectorcraft", "/art/profile-tagged.vectorcraft"];
        crate::opening::queue(app, paths.map(|path| (path.to_string(), None)));
        assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 2);
        crate::opening::tests::open_ready(app);
        crate::opening::tests::open_ready(app);
        let id = open_id::<ProfileMismatchDialog>(app);
        assert_eq!(app.session.documents().len(), before + 1);
        assert!(answer_ok(app, id));
        assert_eq!(app.opening.pending.len(), 1);
        assert!(!crate::opening::any_shown(app), "the remaining profile read stays in the background");
        crate::opening::tests::open_ready(app);
        assert_eq!(app.session.documents().len(), before + 2);
    });
    app.services.read = reader;
}

/// Color Settings change the open question while it is open: OK asks the question as it is now
/// (another working space, or another profile under its name) instead of opening, and opens by the
/// policy once there is no question (the working space is the file's profile). `tagged` (Wide Gamut RGB) asks with the settings in
/// force, the working space sRGB.
fn an_answer_waits_for_the_question_it_answers(app: &mut VectorcraftApp, tagged: &[u8]) {
    let docs = app.session.documents().len();
    crate::io::open_bytes(app, "tagged.vectorcraft", tagged, None).unwrap();
    let id = open_id::<ProfileMismatchDialog>(app);
    app.run("edit.colorSettings", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    answer_ok(app, id);
    assert_eq!(app.session.documents().len(), docs, "not opened under the old question");
    assert!(is_open::<ProfileMismatchDialog>(app), "asked again");
    let working = |app: &VectorcraftApp| app.pending_profile_open.as_ref().and_then(|p| p.file.question()).map(|q| q.working);
    assert_eq!(working(app).as_deref(), Some(cms::canonical_name(cms::DISPLAY_P3)), "about the new working space");
    // Another profile under the working space's name: asked again, in the same words.
    const NAME: &str = "Swapped Working RGB";
    let load = |builtin: &str| cms::register_icc(&cms::icc_bytes(builtin).unwrap(), Some(NAME.into())).unwrap();
    load(cms::DISPLAY_P3);
    app.run("edit.colorSettings", json!({ "rgb": NAME })).unwrap();
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert_eq!(working(app).as_deref(), Some(NAME));
    load(cms::PROPHOTO_RGB);
    cms::set_active(&cms::working_settings()).unwrap();
    app.status("");
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert_eq!(app.ui.status, "Color Settings changed while the profile question was open. Choose again.");
    assert_eq!(app.session.documents().len(), docs, "not opened with the profile that took its place");
    assert!(is_open::<ProfileMismatchDialog>(app), "asked again");
    assert_eq!(working(app).as_deref(), Some(NAME));
    app.run("edit.colorSettings", json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
    let id = open_id::<ProfileMismatchDialog>(app);
    answer_ok(app, id);
    assert!(!is_open::<ProfileMismatchDialog>(app) && app.pending_profile_open.is_none());
    assert_eq!(app.session.documents().len(), docs + 1);
}

/// Swatch Conflict asks again when the conflicts a converting paste raises change while it is open:
/// the destination is assigned another profile, so the pasted swatch converts to another color. OK
/// then pastes nothing and asks about the new conflict; OK on that one pastes as chosen.
fn swatch_conflicts_are_asked_again_when_they_change(app: &mut VectorcraftApp) {
    use super::super::swatch_conflict;
    let swatch = json!({"name": "Brand", "color": "#3366cc", "global": true});
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("swatch.new", swatch.clone()).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Brand"})).unwrap();
    app.run("edit.assignProfile", json!({ "rgb": cms::WIDE_GAMUT_RGB })).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("swatch.new", swatch).unwrap();
    let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let before = count(app);
    let r = app.run("edit.paste", json!({"profileMismatch": "convert"})).unwrap();
    assert_eq!(r["dialog"], swatch_conflict::KIND, "{r}");
    let id = top_id(app);
    let asked = fields(app, id)["conflicts"].clone();
    set_field(app, id, "choice", json!("add")).unwrap();
    app.run("edit.assignProfile", json!({ "rgb": cms::DISPLAY_P3 })).unwrap();
    answer_ok(app, id);
    assert_eq!(count(app), before, "nothing pasted under the old list");
    let id = top_id(app);
    assert_ne!(fields(app, id)["conflicts"], asked, "asked again");
    set_field(app, id, "choice", json!("add")).unwrap();
    answer_ok(app, id);
    assert_eq!(count(app), before + 1);
}

/// Cancel on the paste question pastes nothing, and a null `profileMismatch` asks as leaving it out
/// does. `count` counts the active document's objects.
fn paste_canceled(app: &mut VectorcraftApp, count: impl Fn(&VectorcraftApp) -> usize) {
    let before = count(app);
    for params in [json!({}), json!({ "profileMismatch": null })] {
        assert_eq!(app.run("edit.paste", params.clone()).unwrap(), json!({ "dialog": PASTE_KIND }), "{params} asks");
        answer_cancel(app, paste_id_open());
        assert_eq!(count(app), before);
        assert!(app.pending_paste.is_none());
    }
}

/// Another document becomes the active one while the paste question is open: OK pastes nothing, into
/// neither document, whichever is active.
fn paste_asked_before_another_document_is_active(app: &mut VectorcraftApp) {
    let counts = |app: &VectorcraftApp| -> Vec<(u64, usize)> {
        app.session.documents().iter().map(|st| (st.uid, st.doc.layers[0].children().map_or(0, |c| c.len()))).collect()
    };
    let (asked_in, before) = (app.session.active_index().unwrap(), counts(app));
    assert_eq!(app.run("edit.paste", json!({})).unwrap(), json!({ "dialog": PASTE_KIND }));
    app.run("document.activate", json!({"index": 0})).unwrap();
    answer_ok(app, paste_id_open());
    assert!(app.pending_paste.is_none());
    assert_eq!(counts(app), before, "nothing pasted into any document");
    app.run("document.activate", json!({ "index": asked_in })).unwrap();
}

/// The destination still has a mismatch after reopening the saved contents. Its old approval is retired.
fn paste_asked_before_its_drawing_is_reverted(app: &mut VectorcraftApp) {
    let dir = vectorcraft_testkit::TempDir::new("immediate-profile-mismatch-revert");
    let path = dir.join("destination.vectorcraft");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("shape.rectangle", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
    assert_eq!(app.run("edit.paste", json!({})).unwrap(), json!({ "dialog": PASTE_KIND }));
    let before = app.session.active().unwrap();
    let (uid, reverts) = (before.uid, before.reverts);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let restored = app.session.active().unwrap();
    assert_eq!((restored.uid, restored.reverts), (uid, reverts + 1));
    assert!(app.pending_paste.is_some(), "the old question is still waiting");
    let saved = restored.doc.clone();
    let undo = restored.history.undo.len();

    answer_ok(app, paste_id_open());
    let after = app.session.active().unwrap();
    assert!(after.doc == saved, "the old profile approval must leave the restored drawing intact");
    assert_eq!(after.history.undo.len(), undo);
    assert!(app.pending_paste.is_none());
}

/// A drag of the art of the document `source`, which has RGB colors and is assigned Display P3, into
/// the active one asks as Paste does: Cancel drops nothing, and OK drops it as chosen. When the
/// source document's profile changes while the question is open, OK drops nothing and asks again
/// about the new profile. `count` counts the active document's objects.
fn drop_asks_as_paste_does(app: &mut VectorcraftApp, source: u64, count: impl Fn(&VectorcraftApp) -> usize) {
    let docs = app.session.documents();
    let at = docs.iter().position(|st| st.uid == source).unwrap();
    let source = &docs[at];
    let ids: Vec<u64> = source.doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    let n = ids.len();
    let drop = json!({"sourceDocument": source.uid, "ids": ids, "grab": [0, 0], "at": [50, 50]});
    let before = count(app);
    assert_eq!(app.run(DROP, drop.clone()).unwrap(), json!({ "dialog": PASTE_KIND }));
    assert_eq!(count(app), before, "nothing dropped yet");
    answer_cancel(app, paste_id_open());
    assert_eq!(count(app), before, "Cancel drops nothing");
    assert_eq!(app.run(DROP, drop).unwrap(), json!({ "dialog": PASTE_KIND }));
    // The source document is assigned another profile before OK.
    let asked_in = app.session.active_index().unwrap();
    app.run("document.activate", json!({ "index": at })).unwrap();
    app.session.execute("edit.assignProfile", &json!({ "rgb": cms::WIDE_GAMUT_RGB })).unwrap();
    app.run("document.activate", json!({ "index": asked_in })).unwrap();
    answer_ok(app, paste_id_open());
    assert_eq!(count(app), before, "nothing dropped under the old question");
    let ask = app.pending_paste.as_ref().expect("asked again");
    assert_eq!(ask.mismatches[0]["clipboard"], json!(cms::WIDE_GAMUT_RGB), "about the new profile");
    let model = ask.mismatches[0]["model"].as_str().unwrap().to_string();
    set_field(app, paste_id_open(), &model, json!("convert")).unwrap();
    answer_ok(app, paste_id_open());
    assert!(app.pending_paste.is_none());
    assert_eq!(count(app), before + n);
}

/// The drop's source can keep the same document UID, profile and node ID while Revert replaces the art.
fn a_drop_approval_does_not_copy_restored_source_art() {
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = vectorcraft_doc::NodeId(rect["id"].as_u64().unwrap());
    app.run("paint.setFill", json!({"ids": [id.0], "color": "#3366cc"})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("profile-drop-source-revert");
    let path = dir.join("source.vectorcraft");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    app.run("object.move", json!({"ids": [id.0], "dx": 15, "dy": 0})).unwrap();
    let source = app.session.active().unwrap();
    let (uid, reverts) = (source.uid, source.reverts);
    let moved = source.doc.node(id).unwrap().clone();

    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let destination = app.session.active().unwrap().uid;
    let drop = json!({"sourceDocument": uid, "ids": [id.0], "grab": [0, 0], "at": [50, 50]});
    assert_eq!(app.run(DROP, drop.clone()).unwrap(), json!({"dialog": PASTE_KIND}));

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let restored = app.session.active().unwrap();
    assert_eq!((restored.uid, restored.reverts), (uid, reverts + 1));
    assert!(restored.doc.node(id).is_some_and(|node| node != &moved), "Revert puts different art under the same ID");
    assert_eq!(rgb_profile(&app).as_deref(), Some(cms::DISPLAY_P3));

    app.run("document.activate", json!({"index": 1})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, destination);
    let before = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    answer_ok(&mut app, paste_id_open());
    assert!(app.session.active().unwrap().doc == before, "the old drop approval must leave the destination intact");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert!(app.pending_paste.is_none());

    assert_eq!(app.run(DROP, drop).unwrap(), json!({"dialog": PASTE_KIND}));
    answer_ok(&mut app, paste_id_open());
    let after = app.session.active().unwrap();
    assert_eq!(after.doc.layers[0].children().unwrap().len(), 1, "a fresh approval copies the restored art");
    assert_eq!(after.history.undo.len(), undo + 1);
}

/// Undo can free a source node ID for different artwork without changing the document or profile.
fn a_drop_approval_does_not_copy_source_art_replaced_after_undo() {
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let first = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = first["id"].as_u64().unwrap();
    let source = app.session.active().unwrap();
    let (uid, restores) = (source.uid, source.history_restores);
    let original = source.doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let drop = json!({"sourceDocument": uid, "ids": [id], "grab": [0, 0], "at": [50, 50]});
    assert_eq!(app.run(DROP, drop.clone()).unwrap(), json!({"dialog": PASTE_KIND}));
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let replacement = app.run("shape.rectangle", json!({"x": 35, "y": 35, "width": 12, "height": 14})).unwrap();
    assert_eq!(replacement["id"], json!(id), "Undo frees the old node ID");
    let source = app.session.active().unwrap();
    assert_eq!(source.uid, uid);
    assert_eq!(source.history_restores, restores + 1);
    assert_ne!(source.doc.node(vectorcraft_doc::NodeId(id)), Some(&original));
    assert_eq!(rgb_profile(&app).as_deref(), Some(cms::DISPLAY_P3));
    app.run("document.activate", json!({"index": 1})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    answer_ok(&mut app, paste_id_open());
    assert!(app.session.active().unwrap().doc == before, "stale approval leaves the destination intact");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert!(app.pending_paste.is_none());
    assert_eq!(app.run(DROP, drop).unwrap(), json!({"dialog": PASTE_KIND}));
    answer_ok(&mut app, paste_id_open());
    let after = app.session.active().unwrap();
    assert_eq!(after.doc.layers[0].children().unwrap().len(), 1, "fresh approval still drops the replacement");
    assert_eq!(after.history.undo.len(), undo + 1);
}

/// A paste question about both models has a choice for each, starting on its model's policy, and
/// setting one model's choice in the dialog leaves the other's as it was.
#[test]
fn a_paste_question_about_both_models_has_a_choice_for_each() {
    let both = [
        json!({"model": "rgb", "clipboard": "Wide RGB", "document": "sRGB", "default": "preserveNumbers", "convertible": true}),
        json!({"model": "cmyk", "clipboard": "Ink A", "document": "Ink B", "default": "convert", "convertible": true}),
    ];
    assert_eq!(first_choice(&both), json!({"rgb": "preserveNumbers", "cmyk": "convert"}));
    assert_eq!(first_choice(&both[1..]), json!("convert"), "one model starts on its policy");
    let mut app = app();
    open_paste(&mut app, "edit.paste", &json!({}), both.to_vec()).expect("a window to ask in").unwrap();
    let id = paste_id_open();
    let (rgb, cmyk) = (|app: &VectorcraftApp| fields(app, id)["rgb"].clone(), |app: &VectorcraftApp| fields(app, id)["cmyk"].clone());
    assert_eq!((rgb(&app), cmyk(&app)), (json!("preserveNumbers"), json!("convert")), "each starts on its model's policy");
    set_field(&app, id, "cmyk", json!("preserveNumbers")).unwrap();
    assert_eq!((rgb(&app), cmyk(&app)), (json!("preserveNumbers"), json!("preserveNumbers")));
    set_field(&app, id, "rgb", json!("convert")).unwrap();
    assert_eq!((rgb(&app), cmyk(&app)), (json!("convert"), json!("preserveNumbers")), "the other model keeps its choice");
    assert_eq!(
        chosen(&DialogFields::from_pairs([("rgb", "convert"), ("cmyk", "preserveNumbers")]), &both),
        json!({"rgb": "convert", "cmyk": "preserveNumbers"})
    );
}

/// A lost graphics context cancels only the question it showed. A deferred question still opens
/// on the replacement host and can be answered there.
fn a_replaced_context_releases_profile_questions(tagged: &[u8]) {
    for closed in [false, true] {
        let mut app = app();
        let ctx = app.ui_ctx.clone().unwrap();
        crate::io::open_bytes(&mut app, "lost.vectorcraft", tagged, None).unwrap();
        crate::io::open_bytes(&mut app, "next.vectorcraft", tagged, None).unwrap();
        let before = app.session.documents().len();
        if closed {
            let id = open_id::<ProfileMismatchDialog>(&app);
            host(&app, |h| assert!(h.cancel_by_id(&ctx, id)));
        }
        app.adopt_context(&ctx);
        assert!(app.pending_profile_open.is_some(), "same-context adoption keeps the unsettled question");
        let fresh = crate::testing::ui_context();
        app.adopt_context(&fresh);
        assert!(app.pending_profile_open.is_none(), "the lost host's question must not hold later files");
        pump(&mut app);
        assert!(app.queued_profile_opens.is_empty(), "the deferred question moved to the replacement host");
        let id = open_id::<ProfileMismatchDialog>(&app);
        answer_ok(&mut app, id);
        assert_eq!(app.session.documents().len(), before + 1, "only the deferred file opens");
        assert!(app.pending_profile_open.is_none());
    }
}

/// With Color Settings' Ask boxes on, File › Open asks about a document whose profile is not the
/// working space, or that has none, and opens it as chosen; Cancel doesn't open it, and a profile the
/// list doesn't offer is refused with the question still open. Paste, and a drag from another
/// document, ask about colors from another profile and paste or drop as chosen. With the boxes off,
/// nothing asks. An open asked or confirmed under automation roots finishes under them, and a paste
/// asked in one document pastes nothing once another is active.
#[test]
fn opening_and_pasting_ask_about_profiles() {
    const CHILD: &str = "VECTORCRAFT_TEST_PROFILE_PROMPTS";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: change them in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "dialogs::profile_mismatch::tests::opening_and_pasting_ask_about_profiles", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated profile prompt test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let mut app = app();
    let (tagged, plain) = (file(Some(cms::WIDE_GAMUT_RGB)), file(None));
    // The boxes are off: the document opens as the policy says.
    let r = crate::io::open_bytes(&mut app, "tagged.vectorcraft", &tagged, None).unwrap();
    assert!(r.get("index").is_some() && !is_open::<ProfileMismatchDialog>(&app));
    assert_eq!(rgb_profile(&app).as_deref(), Some(cms::WIDE_GAMUT_RGB));

    // Profile Mismatches: Ask When Opening.
    app.run("edit.colorSettings", json!({"askMismatchOpen": true, "rgbPolicy": "convert"})).unwrap();
    let docs = app.session.documents().len();
    let r = crate::io::open_bytes(&mut app, "tagged.vectorcraft", &tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }));
    assert_eq!(app.session.documents().len(), docs, "not open yet");
    let id = open_id::<ProfileMismatchDialog>(&app);
    assert_eq!(fields(&app, id)["action"], "convertToWorking", "the policy's choice comes first");
    // Cancel: nothing opens.
    answer_cancel(&mut app, id);
    assert!(app.pending_profile_open.is_none() && !is_open::<ProfileMismatchDialog>(&app));
    assert_eq!(app.session.documents().len(), docs);
    crate::io::open_bytes(&mut app, "tagged.vectorcraft", &tagged, None).unwrap();
    let id = open_id::<ProfileMismatchDialog>(&app);
    set_field(&app, id, "action", json!("useEmbedded")).unwrap();
    answer_ok(&mut app, id);
    assert!(!is_open::<ProfileMismatchDialog>(&app) && app.pending_profile_open.is_none());
    assert_eq!(app.session.documents().len(), docs + 1);
    assert_eq!(rgb_profile(&app).as_deref(), Some(cms::WIDE_GAMUT_RGB), "kept, though the policy converts");

    open_asked_under_roots(&mut app, &tagged);
    open_confirmed_under_roots(&mut app, &tagged);
    links_read_under_the_roots_of_the_open(&mut app);
    files_opened_together_ask_in_turn(&mut app, &tagged);
    a_question_waits_for_an_open_dialog(&mut app, &tagged);
    a_file_waiting_for_its_question_is_not_read_again(&mut app, &tagged);
    #[cfg(unix)]
    the_read_from_before_waits_for_the_answer_about_the_new_file(&tagged);
    a_background_open_whose_question_is_gone_finishes_off_the_ui_thread(&mut app, &tagged);
    files_picked_together_keep_background_visibility_through_profile_confirmation(&mut app, &tagged);
    files_picked_together_wait_for_deferred_profile_questions(&mut app, &tagged);
    a_replaced_context_releases_profile_questions(&tagged);
    an_image_file_asks_about_the_profile_it_embeds(&mut app);

    // Missing Profiles: Ask When Opening, and a profile the list doesn't offer.
    app.run("edit.colorSettings", json!({"askMismatchOpen": false, "askMissingOpen": true, "rgbPolicy": "preserveEmbedded"})).unwrap();
    an_image_file_without_a_profile_asks_about_it(&mut app);
    text_options_are_remembered_once_the_question_is_answered();
    crate::io::open_bytes(&mut app, "plain.vectorcraft", &plain, None).unwrap();
    let id = open_id::<ProfileMismatchDialog>(&app);
    assert_eq!(fields(&app, id)["action"], "leaveAsIs");
    set_field(&app, id, "action", json!("assignProfile")).unwrap();
    assert!(set_field(&app, id, "profile", json!(cms::DEVICE_CMYK)).is_err(), "a CMYK profile for an RGB file");
    assert!(is_open::<ProfileMismatchDialog>(&app) && app.pending_profile_open.is_some(), "still asking");
    set_field(&app, id, "profile", json!(cms::canonical_name(cms::DISPLAY_P3))).unwrap();
    answer_ok(&mut app, id);
    assert_eq!(rgb_profile(&app).as_deref(), Some(cms::DISPLAY_P3));
    assert!(app.session.doc().unwrap().is_dirty(), "assigning changed the document");
    let assigned = app.session.active().unwrap().uid;

    // Profile Mismatches: Ask When Pasting.
    app.run("edit.colorSettings", json!({"askMissingOpen": false, "askMismatchPaste": true})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let before = count(&app);
    let r = app.run("edit.paste", json!({})).unwrap();
    assert_eq!(r, json!({ "dialog": PASTE_KIND }));
    let model = app.pending_paste.as_ref().unwrap().mismatches[0]["model"].as_str().unwrap().to_string();
    set_field(&app, paste_id_open(), &model, json!("convert")).unwrap();
    answer_ok(&mut app, paste_id_open());
    assert!(app.pending_paste.is_none());
    assert!(count(&app) > before, "pasted as chosen");
    // Cancel pastes nothing; with the box off nothing asks.
    paste_canceled(&mut app, count);
    paste_asked_before_another_document_is_active(&mut app);
    paste_asked_before_its_drawing_is_reverted(&mut app);
    a_drop_approval_does_not_copy_restored_source_art();
    a_drop_approval_does_not_copy_source_art_replaced_after_undo();
    drop_asks_as_paste_does(&mut app, assigned, count);
    let before = count(&app);
    app.run("edit.colorSettings", json!({"askMismatchPaste": false})).unwrap();
    let r = app.run("edit.paste", json!({})).unwrap();
    assert_eq!(r["profileMismatch"][0]["choice"], "preserveNumbers");
    assert_eq!(count(&app), before + 1);
    swatch_conflicts_are_asked_again_when_they_change(&mut app);
    all_artboards_leaves_backgrounds_out(&mut app);
    all_artboards_asks_no_swatch_conflict_for_backgrounds(&mut app);
    // It changes the working space: last.
    app.run("edit.colorSettings", json!({"askMismatchOpen": true})).unwrap();
    an_answer_waits_for_the_question_it_answers(&mut app, &tagged);
}

/// While a panel shows in its icon column's flyout, a file opened with Ask When Opening on asks its profile question at
/// once. A file opened while a message is open waits for the message, then asks while the flyout still shows (#11411).
#[test]
fn a_profile_question_asks_while_a_panel_shows_in_its_flyout() {
    const CHILD: &str = "VECTORCRAFT_TEST_PROFILE_FLYOUT";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: change them in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "dialogs::profile_mismatch::tests::a_profile_question_asks_while_a_panel_shows_in_its_flyout", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated profile flyout test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let (mut app, mut frame) = crate::opening::tests::with_panel_in_flyout();
    let ctx = app.ui_ctx.clone().expect("a window context");
    app.run("edit.colorSettings", json!({"askMismatchOpen": true})).unwrap();
    let tagged = file(Some(cms::WIDE_GAMUT_RGB));
    let docs = app.session.documents().len();
    let r = crate::io::open_bytes(&mut app, "tagged.vectorcraft", &tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND }), "asked at once");
    let id = open_id::<ProfileMismatchDialog>(&app);
    answer_cancel(&mut app, id);
    frame(&mut app);
    crate::opening::tests::assert_only_the_flyout(&app);

    crate::dialogs::confirm::tell(&mut app, "Waiting", "");
    frame(&mut app);
    let r = crate::io::open_bytes(&mut app, "tagged.vectorcraft", &tagged, None).unwrap();
    assert_eq!(r, json!({ "dialog": OPEN_KIND, "queued": true }), "waits for the message");
    let message = open_id::<crate::dialogs::confirm::Message>(&app);
    assert!(host(&app, |h| h.cancel_by_id(&ctx, message)), "the message closed");
    frame(&mut app);
    frame(&mut app);
    assert!(is_open::<ProfileMismatchDialog>(&app) && app.pending_profile_open.is_some(), "then it asks");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    let id = open_id::<ProfileMismatchDialog>(&app);
    answer_ok(&mut app, id);
    assert_eq!(app.session.documents().len(), docs + 1, "OK opens the file");
}

/// Convert is offered only for a model whose colors can convert (`convertible`).
#[test]
fn convert_needs_both_profiles() {
    let stuck = json!({"model": "rgb", "clipboard": "Gone", "document": "sRGB", "default": "preserveNumbers", "convertible": false});
    let free = json!({"model": "rgb", "clipboard": "Wide RGB", "document": "sRGB", "default": "convert", "convertible": true});
    assert!(allowed(&stuck, "preserveNumbers") && !allowed(&stuck, "convert"));
    assert!(allowed(&free, "convert") && allowed(&json!({"model": "rgb"}), "convert"));
}

/// Paste on All Artboards asks about what it brings, without the backgrounds of copied artboards.
fn all_artboards_leaves_backgrounds_out(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "color": "#3366cc"})).unwrap();
    app.run("edit.assignProfile", json!({ "rgb": cms::WIDE_GAMUT_RGB })).unwrap();
    app.run("artboard.copy", json!({"index": 0})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let listed = |app: &mut VectorcraftApp, command: &str| paste_mismatches(app, command, &json!({})).map(|m| m.len());
    assert_eq!(listed(app, "edit.paste"), Some(1), "the background is RGB");
    assert_eq!(listed(app, ALL_ARTBOARDS), Some(0));
}

/// Swatch Conflict for Paste on All Artboards asks about the colors it brings, without the
/// backgrounds of copied artboards: pasting back into the document the art came from, where only
/// the RGB background now has another profile, converts nothing, so the edited CMYK swatch is no
/// conflict and the paste runs. A plain paste converts the background and asks.
fn all_artboards_asks_no_swatch_conflict_for_backgrounds(app: &mut VectorcraftApp) {
    use super::super::swatch_conflict;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": {"c": 20, "m": 40, "y": 60, "k": 10}, "global": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"swatch": "Brand"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "color": "#3366cc"})).unwrap();
    app.run("edit.assignProfile", json!({ "rgb": cms::WIDE_GAMUT_RGB })).unwrap();
    app.run("artboard.copy", json!({"index": 0})).unwrap();
    app.run("edit.assignProfile", json!({ "rgb": null })).unwrap();
    app.run("swatch.edit", json!({"name": "Brand", "color": {"c": 60, "m": 40, "y": 20, "k": 0}})).unwrap();
    let r = app.run("edit.paste", json!({"profileMismatch": "convert"})).unwrap();
    assert_eq!(r["dialog"], swatch_conflict::KIND, "{r}");
    answer_cancel(app, swatch_conflict::id(app).expect("Swatch Conflict is open"));
    let r = app.run(ALL_ARTBOARDS, json!({"profileMismatch": "convert"})).unwrap();
    assert!(r.get("dialog").is_none() && r["ids"].as_array().is_some_and(|ids| !ids.is_empty()), "{r}");
    assert!(swatch_conflict::id(app).is_none());
}
