use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, EventClipboard, Flavor, TryLaterRead};
use craft_image_codecs::Format::{Bmp, Png, Tiff};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{BITMAP, Flavour, PNG, TEXT};

use super::*;
use crate::Services;
use crate::place::{DropAt, DropTarget};
use crate::tests::picks::{answer_dialog, cancel_dialog, open_dialogs};

include!("../tests/support/placing/tests.rs");

/// Waits until the read that was started has finished on its job (the held reader was let go).
fn read_finished(app: &VectorcraftApp) {
    app.placing.reading.wait_ended(&app.placing.lane);
}

/// A wait for a Place read to end, when no read was started, fails at once instead of waiting.
#[test]
fn a_wait_for_a_read_that_never_started_fails_at_once() {
    let app = app(true);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_finished(&app)));
    let text = failed.err().and_then(|p| p.downcast_ref::<&str>().map(|m| (*m).to_string())).unwrap_or_default();
    assert!(text.contains("the Place worker stopped before a read completed"), "the wait fails at once: {text:?}");
}

/// The key of the top dialog the window has open.
fn top_dialog(app: &VectorcraftApp) -> Option<String> {
    open_dialogs(app).last().and_then(|d| d.key.clone())
}

/// Whether the Swatch Conflict question is the top dialog.
fn swatches_asked(app: &VectorcraftApp) -> bool {
    top_dialog(app).as_deref() == Some(crate::dialogs::swatch_conflict::KIND)
}

/// Answers the Swatch Conflict question with Add (`ok`) or Cancel, and lets the paste waiting on it take the answer.
fn answer_swatches(app: &mut VectorcraftApp, ok: bool) {
    let id = crate::dialogs::swatch_conflict::id(app).expect("the Swatch Conflict question is open");
    if ok {
        answer_dialog(app, id, &[("choice", json!("add"))], true);
    } else {
        cancel_dialog(app, id);
    }
    settle_swatch_paste(app);
}

/// Cancels the top dialog.
fn cancel_top(app: &mut VectorcraftApp) {
    let id = open_dialogs(app).last().map(|d| d.id).expect("a dialog is open");
    cancel_dialog(app, id);
}

/// The lines the open Place dialog shows about its files.
fn place_lines(app: &VectorcraftApp) -> Vec<String> {
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.get::<crate::dialogs::place::PlaceDialog>().map(|d| d.info.clone())).expect("the Place dialog is open")
}

/// No clipboard of the system's, as an app without a host clipboard has: copies stay inside the app.
fn no_system_clipboard(app: &mut VectorcraftApp) {
    app.clipboard = Clipboard::new(EventClipboard::new(|| 0, |_| Ok(0)));
}

/// A clipboard any thread may open (Windows) is read only by the paste's work: art and text in
/// the paste order, and the bitmap that text standing in for a picture gives way to.
#[test]
fn an_any_thread_clipboard_paste_reads_text_vector_and_picture_on_the_worker() {
    use vectorcraft_engine::cmd::clipboard::{PASTE_ORDER, SVG};

    for (vector, text, bitmap, expected) in [
        (true, "https://example.test/picture.png", true, SVG),
        (false, "keep this text", true, TEXT),
        (false, "https://example.test/picture.png", true, PNG),
        (false, "https://example.test/picture.png", false, TEXT),
    ] {
        let (mut app, _) = pasting_app(true, None, Some("UI clipboard text"), false);
        let main = std::thread::current().id();
        let trace = Arc::new(Mutex::new(Vec::new()));
        let reads = trace.clone();
        app.services.clipboard_read_later = Some(Box::new(move |mimes| {
            assert_eq!(mimes, PASTE_ORDER);
            let reads = reads.clone();
            Some(Box::new(move |mimes| {
                assert_ne!(std::thread::current().id(), main);
                reads.lock().unwrap().push(mimes.contains(&BITMAP));
                Ok(if vector && mimes.contains(&SVG) {
                    Some(Flavor::new(SVG, b"<svg/>".to_vec()))
                } else if mimes.contains(&TEXT) {
                    Some(Flavor::text(text))
                } else {
                    bitmap.then(|| Flavor::new(PNG, picture(Png, 3, 2)))
                })
            }))
        }));
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().unwrap();
        assert!(trace.lock().unwrap().is_empty());
        let (result, _) = std::thread::spawn(work).join().unwrap();
        assert_eq!(result.unwrap().unwrap().into_flavour().mime, expected);
        let reads = trace.lock().unwrap();
        assert_eq!(reads.as_slice(), if vector || text == "keep this text" { &[false][..] } else { &[false, true, true][..] });
    }
}

/// A square that another Craft app copied, filled with `color` through the global swatch Brand in a
/// document assigned `profiles` → its objects and the numbers of its fill.
fn objects_copied_in(profiles: &Value, color: Value) -> (Flavor, vectorcraft_color::Color) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("edit.assignProfile", profiles).unwrap();
    s.execute("swatch.new", &json!({"name": "Brand", "color": color, "global": true})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [id], "swatch": "Brand"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let fill = s.clipboard.nodes[0].appearance.fill_paint().color().unwrap();
    (Flavor::new(vectorcraft_engine::cmd::clipboard::OBJECTS, s.clipboard.to_objects_bundle().unwrap()), fill)
}

/// The fill of the one object that is selected.
fn selected_fill(app: &VectorcraftApp) -> Option<vectorcraft_color::Color> {
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "{}", app.ui.status);
    st.doc.node(st.selection.objects[0]).unwrap().appearance.fill_paint().color()
}

/// An [`app`] that converts the colors of the images its documents take in, with [`wide_gamut_png`]
/// placed linked → the image's id.
fn converting_app(background: bool) -> (VectorcraftApp, u64) {
    let mut app = app(background);
    app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
    let path = saved("embed-policy", "wide.png", &wide_gamut_png());
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    (app, id)
}

/// Embed Image, Break Link and the menu's Embed Image convert the images Color Settings' policies
/// change off the UI thread, with the progress window, and embed them as at once. A policy changed
/// meanwhile is followed, Cancel embeds nothing, and automation embeds at once.
#[test]
fn images_the_color_policies_change_are_converted_off_the_ui_thread_when_embedded() {
    if !crate::testing::in_own_process("placing::tests::images_the_color_policies_change_are_converted_off_the_ui_thread_when_embedded") {
        return;
    }
    let menu = |app: &mut VectorcraftApp, ids: Vec<u64>| crate::menus::invoke(app, "links.embed", json!({ "ids": ids }));
    type Embed = fn(&mut VectorcraftApp, Vec<u64>);
    let ways: [(Embed, &str); 3] =
        [(crate::panels::links::embed_images, "Embedded 1 image"), (crate::panels::links::break_link, "Broke 1 link"), (menu, "")];
    for (embed, line) in ways {
        for changed in [false, true] {
            let change = |app: &mut VectorcraftApp| {
                if changed {
                    app.run("edit.colorSettings", json!({"rgbPolicy": "off"})).unwrap();
                }
            };
            let (mut at_once, id) = converting_app(false);
            change(&mut at_once);
            embed(&mut at_once, vec![id]);
            assert!(at_once.placing.pending.is_empty() && !links_keep_times(&at_once), "{line}: embedded");

            let (mut app, id) = converting_app(true);
            let before = state(&app);
            embed(&mut app, vec![id]);
            assert_eq!(app.placing.pending.len(), 1, "{line}");
            assert_eq!(app.ui.status, "Embedding wide.png…");
            let shown = super::shown(&app).unwrap();
            assert_eq!((shown.title.as_str(), shown.step.as_str()), ("Embedding wide.png…", "Converting colors…"));
            assert!(state(&app) == before, "{line}: nothing is embedded until the colors are converted");
            wait(&mut app);
            change(&mut app);
            settled(&mut app);
            assert!(state(&app).0 == state(&at_once).0, "{line}, changed: {changed}: embedded as at once");
            assert_eq!(state(&app).2, before.2 + 1, "one undo step");
            assert!(app.ui.status.starts_with(line) && !app.ui.status.starts_with("Embedding"), "{}", app.ui.status);
        }
    }

    // Embed Image of the selection is recorded as it is given, so an action replays it on another
    // selection. After the selection changed meanwhile it still embeds the images it was given for.
    for deselects in [false, true] {
        let (mut app, id) = converting_app(true);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "links.embed", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        if deselects {
            app.run("select.none", json!({})).unwrap();
        }
        placed(&mut app);
        assert!(!links_keep_times(&app), "embedded: {}", app.ui.status);
        let recorded = if deselects { json!({"ids": [id]}) } else { json!({}) };
        assert_eq!(app.session.journal.last(), Some(&("links.embed".to_string(), recorded)));
    }

    // An image deleted meanwhile leaves the others to embed.
    let (mut app, id) = converting_app(true);
    let path = saved("embed-policy", "second.png", &wide_gamut_png());
    let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id, second]);
    assert_eq!(app.ui.status, "Embedding 2 images…");
    app.run("select.set", json!({"ids": [second]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
    assert!(!links_keep_times(&app), "the first image is embedded");

    // Embed Image given again before the first one is done leaves that one's result as it is.
    let (mut app, id) = converting_app(true);
    let undo = state(&app).2;
    for _ in 0..2 {
        crate::panels::links::embed_images(&mut app, vec![id]);
    }
    assert_eq!(app.placing.pending.len(), 2);
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
    assert_eq!(state(&app).2, undo + 1, "one undo step");

    // The Links panel's own command says that the image is embedded later.
    let (mut app, id) = converting_app(true);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let h = crate::tests::panel_harness::Panel::new(app, crate::panels::links::show);
    let mut app = h.app();
    let reply = crate::panels::links::run(&mut app, "ui.links.embed", &json!({}));
    assert_eq!(reply, Some(Ok(json!({"background": true, "status": "Embedding wide.png…"}))));
    placed(&mut app);
    assert!(!links_keep_times(&app), "embedded once it is converted");
    drop(app);

    let (mut app, id) = converting_app(true);
    let before = state(&app);
    crate::panels::links::embed_images(&mut app, vec![id]);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    poll(&mut app);
    assert!(state(&app) == before && app.ui.status.is_empty(), "Cancel embeds nothing: {}", app.ui.status);
    app.run("links.embed", json!({"ids": [id]})).unwrap();
    assert!(app.placing.pending.is_empty() && state(&app) != before, "automation embeds at once");
}

/// Embed Image reads the file of an image that shows its saved preview off the UI thread, also under
/// policies that change no image. The progress window says that the file is read.
#[test]
fn a_file_is_read_off_the_ui_thread_to_embed_an_image_that_shows_its_preview() {
    if !crate::testing::in_own_process("placing::tests::a_file_is_read_off_the_ui_thread_to_embed_an_image_that_shows_its_preview") {
        return;
    }
    // Larger than a preview, so that the document saves one.
    let png = picture(craft_image_codecs::Format::Png, 300, 20);
    let path = saved("embed-preview", "red.png", &png);
    let document = std::path::Path::new(&path).with_file_name("linked.vectorcraft").to_string_lossy().into_owned();
    let mut placing = app(true);
    placing.run("edit.colorSettings", json!({"rgbPolicy": "preserveEmbedded", "cmykPolicy": "preserveEmbedded"})).unwrap();
    let id = placing.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    placing.session.execute("file.saveAs", &json!({"path": document})).unwrap();
    std::fs::remove_file(&path).unwrap();

    let mut app = app(true);
    app.session.execute("document.open", &json!({"path": document})).unwrap();
    saved("embed-preview", "red.png", &png);
    crate::panels::links::embed_images(&mut app, vec![id]);
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
    let shown = super::shown(&app).unwrap();
    assert_eq!((shown.title.as_str(), shown.step.as_str()), ("Embedding red.png…", "Reading the file…"));
    wait(&mut app);
    std::fs::remove_file(&path).unwrap();
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
    let doc = &app.session.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Image(im) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("an image") };
    assert!(im.link.is_none() && *doc.images[&im.key].bytes == png, "embedded from what was read");
}

/// An image relinked while its colors convert keeps its new link, also to a file of the same name and
/// content, or at the same path with other content. The others are embedded.
#[test]
fn an_image_relinked_while_it_converts_keeps_its_new_link() {
    if !crate::testing::in_own_process("placing::tests::an_image_relinked_while_it_converts_keeps_its_new_link") {
        return;
    }
    let small = picture(craft_image_codecs::Format::Png, 30, 30);
    for (folder, name, bytes) in
        [("embed-relinked", "other.png", &small), ("embed-relinked-again", "second.png", &wide_gamut_png()), ("embed-relinked", "second.png", &small)]
    {
        let (mut app, id) = converting_app(true);
        let path = saved("embed-relinked", "second.png", &wide_gamut_png());
        let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
        crate::panels::links::embed_images(&mut app, vec![id, second]);
        let other = saved(folder, name, bytes);
        app.run("links.relink", json!({"ids": [second], "path": other})).unwrap();
        placed(&mut app);
        assert!(app.ui.status.starts_with("Embedded 1 image"), "{folder}/{name}: {}", app.ui.status);
        let link = |id| match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Image(im) => im.link.as_ref().map(|link| link.path.clone()),
            _ => panic!("an image"),
        };
        assert_eq!((link(id), link(second)), (None, Some(other)));
    }
}

/// An image whose file changed and that Update Link read again while its colors convert is embedded
/// with the pixels its file has now.
#[test]
fn an_image_updated_while_it_converts_is_embedded_as_its_file_is_now() {
    if !crate::testing::in_own_process("placing::tests::an_image_updated_while_it_converts_is_embedded_as_its_file_is_now") {
        return;
    }
    let (mut app, id) = converting_app(true);
    let path = saved("embed-updated", "second.png", &wide_gamut_png());
    let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id, second]);
    saved("embed-updated", "second.png", &picture(craft_image_codecs::Format::Png, 30, 30));
    assert_eq!(app.run("links.update", json!({"ids": [second]})).unwrap()["updated"], json!([second]));
    // The updated image is read again after the first read.
    settled(&mut app);
    assert!(app.ui.status.starts_with("Embedded 2 images"), "{}", app.ui.status);
    let image = |id| match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Image(im) => (im.link.is_none(), im.width, im.height),
        _ => panic!("an image"),
    };
    assert_eq!((image(id), image(second)), ((true, 20, 10), (true, 30, 30)));
}

/// When the file Update Link read again while its image waits has colors to convert too, they are
/// converted off the UI thread before the image is embedded.
#[test]
fn an_updated_image_is_converted_off_the_ui_thread_before_it_is_embedded() {
    if !crate::testing::in_own_process("placing::tests::an_updated_image_is_converted_off_the_ui_thread_before_it_is_embedded") {
        return;
    }
    let (mut app, first) = converting_app(true);
    let path = saved("embed-updated-wide", "second.png", &wide_gamut_png());
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![first, id]);
    wait(&mut app);
    let updated = wide_gamut_picture(30, 30, [100, 160, 100]);
    saved("embed-updated-wide", "second.png", &updated);
    assert_eq!(app.run("links.update", json!({"ids": [id]})).unwrap()["updated"], json!([id]));
    // The thread that converts them is kept busy until the check below.
    let ((started, busy), (free, freed)) = (channel(), channel::<()>());
    let hold = Box::new(move |_: &Lane| {
        let _ = started.send(());
        let _ = freed.recv();
    });
    app.placing.lane.push(&*app.jobs(), "vectorcraft-place", hold);
    busy.recv().unwrap();
    let before = state(&app);
    poll(&mut app);
    assert!(app.placing.pending.len() == 1 && state(&app) == before, "nothing is embedded until the new colors are converted");
    drop(free);
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 2 images"), "{}", app.ui.status);
    let doc = &app.session.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Image(im) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("an image") };
    assert_eq!((im.link.is_none(), im.width, im.height), (true, 30, 30));
    assert!(*doc.images[&im.key].bytes != *updated, "its colors are converted");
}

/// An image that Update Links read again while an embed of it was waiting is converted off the UI
/// thread too, also when the color settings changed as well, and is embedded as at once.
#[test]
fn an_image_updated_while_it_converts_is_converted_again_off_the_ui_thread() {
    if !crate::testing::in_own_process("placing::tests::an_image_updated_while_it_converts_is_converted_again_off_the_ui_thread") {
        return;
    }
    for policy in ["convert", "off"] {
        let update = |app: &mut VectorcraftApp, id: u64| {
            saved("embed-policy", "wide.png", &wide_gamut_picture(20, 10, [160, 100, 60]));
            assert_eq!(app.run("links.update", json!({"ids": [id]})).unwrap()["updated"], json!([id]));
            app.run("edit.colorSettings", json!({"rgbPolicy": policy})).unwrap();
        };
        let (mut at_once, id) = converting_app(false);
        update(&mut at_once, id);
        crate::panels::links::embed_images(&mut at_once, vec![id]);
        assert!(!links_keep_times(&at_once), "embedded: {}", at_once.ui.status);

        let (mut app, id) = converting_app(true);
        crate::panels::links::embed_images(&mut app, vec![id]);
        wait(&mut app);
        update(&mut app, id);
        let p = &mut app.placing.pending[0];
        p.ready = p.done.try_recv().ok();
        assert!(decode_again(&mut app), "{policy}: the updated image is converted on the thread that reads placed files");
        wait(&mut app);
        let p = &mut app.placing.pending[0];
        p.ready = p.done.try_recv().ok();
        assert!(p.ready.as_ref().is_some_and(Result::is_ok), "{policy}: converted");
        assert!(!decode_again(&mut app), "{policy}: it is converted once");
        placed(&mut app);
        assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
        assert!(state(&app).0 == state(&at_once).0, "{policy}: embedded as at once");
    }
}

/// The progress window names what an embed does once it is made again for other color settings: converting the colors, or
/// only reading the file when the new policies keep them.
#[test]
fn an_embed_made_again_shows_whether_it_converts_colors() {
    if !crate::testing::in_own_process("placing::tests::an_embed_made_again_shows_whether_it_converts_colors") {
        return;
    }
    let (mut app, id) = converting_app(true);
    crate::panels::links::embed_images(&mut app, vec![id]);
    assert_eq!(super::shown(&app).unwrap().step, "Converting colors…");
    for (policy, step) in [("preserveEmbedded", "Reading the file…"), ("convert", "Converting colors…")] {
        wait(&mut app);
        let p = &mut app.placing.pending[0];
        p.ready = p.done.try_recv().ok();
        app.run("edit.colorSettings", json!({"rgbPolicy": policy, "cmykPolicy": "preserveEmbedded"})).unwrap();
        assert!(decode_again(&mut app), "{policy}: the images are made for the new policies");
        assert_eq!(super::shown(&app).unwrap().step, step, "{policy}");
    }
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
}

/// An embed whose document was closed meanwhile says so.
#[test]
fn an_embed_whose_document_was_closed_says_so() {
    if !crate::testing::in_own_process("placing::tests::an_embed_whose_document_was_closed_says_so") {
        return;
    }
    let (mut app, id) = converting_app(true);
    crate::panels::links::embed_images(&mut app, vec![id]);
    app.session.execute("file.close", &json!({})).unwrap();
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't embed wide.png: the document was closed");
}

/// Replace Image of image `id` with the file at `path`, which the user picks.
fn replace_image(app: &mut VectorcraftApp, id: u64, path: &str) {
    let picker = crate::tests::picks::scripted(app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::panels::links::replace(app, vec![id]);
    picker.answer(&[path]);
    crate::tests::picks::poll(app, &ctx);
}

/// OK in the Relink dialog for image `id`, with the file at `path`.
fn ok_relink(app: &mut VectorcraftApp, id: u64, path: &str) {
    let _picker = crate::tests::picks::scripted(app);
    app.run("ui.relinkDialog", json!({"ids": [id]})).unwrap();
    let dialog = open_dialogs(app).last().unwrap().id;
    answer_dialog(app, dialog, &[("path", json!(path))], true);
}

/// Relink to Folder of image `id`, with the folder of the file at `path`.
fn relink_to_its_folder(app: &mut VectorcraftApp, id: u64, path: &str) {
    let picker = crate::tests::picks::scripted(app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::panels::links::relink_to_folder(app, vec![id]);
    picker.answer(&[&std::path::Path::new(path).parent().unwrap().to_string_lossy()]);
    crate::tests::picks::poll(app, &ctx);
}

/// An [`app`] with a picture placed linked, and another picture of the same name in another folder, both in folders of
/// `test`'s own → the app, the image's id and the other picture's path.
fn relinking_app(test: &str, background: bool) -> (VectorcraftApp, u64, String) {
    let mut app = app(background);
    let first = saved(&format!("{test}-from"), "photo.png", &picture(Png, 20, 10));
    let id = app.run("file.place", json!({"path": first})).unwrap()["ids"][0].as_u64().unwrap();
    (app, id, saved(&format!("{test}-to"), "photo.png", &picture(Png, 30, 30)))
}

/// Replace Image, the Relink dialog and Relink to Folder read and decode the file off the UI thread,
/// then relink as at once, in one undo step.
#[test]
fn a_file_is_read_off_the_ui_thread_to_relink_an_image() {
    if !crate::testing::in_own_process("placing::tests::a_file_is_read_off_the_ui_thread_to_relink_an_image") {
        return;
    }
    type Relink = fn(&mut VectorcraftApp, u64, &str);
    let ways: [(Relink, &str); 3] =
        [(replace_image, "Replaced 1 image"), (ok_relink, "Relinked 1 image"), (relink_to_its_folder, "Relinked 1 image")];
    for (n, (relink, line)) in ways.into_iter().enumerate() {
        let (mut at_once, id, path) = relinking_app("relink", false);
        relink(&mut at_once, id, &path);
        assert!(at_once.placing.pending.is_empty(), "way {n}");

        let (mut app, id, path) = relinking_app("relink", true);
        let before = state(&app);
        assert!(state(&at_once).0 != before.0, "way {n}: relinked");
        relink(&mut app, id, &path);
        assert_eq!((app.placing.pending.len(), app.ui.status.as_str()), (1, "Relinking photo.png…"), "way {n}");
        assert!(state(&app) == before, "way {n}: nothing is relinked until the file is read");
        wait(&mut app);
        // The command does not read the file again: it holds no picture any more.
        std::fs::write(&path, b"no picture").unwrap();
        placed(&mut app);
        assert_eq!(app.ui.status, line, "way {n}");
        assert!(state(&app).0 == state(&at_once).0, "way {n}: relinked as at once");
        assert_eq!(state(&app).2, before.2 + 1, "way {n}: one undo step");
    }
}

/// A relink that is canceled, or whose image is deleted or document closed while its file is read,
/// relinks nothing, and a file that can't be read is named in the status bar. `links.relink` from
/// automation runs at once.
#[test]
fn a_relink_stopped_while_its_file_is_read_changes_nothing() {
    let (mut app, id, path) = relinking_app("relink-stopped", true);
    let before = state(&app);
    replace_image(&mut app, id, &path);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    poll(&mut app);
    assert!(state(&app) == before && app.ui.status.is_empty(), "canceled: {}", app.ui.status);

    let broken = saved("relink-stopped-to", "broken.png", b"no picture");
    replace_image(&mut app, id, &broken);
    placed(&mut app);
    assert!(state(&app) == before && app.ui.status.contains("broken.png"), "{}", app.ui.status);

    replace_image(&mut app, id, &path);
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    let cleared = state(&app);
    placed(&mut app);
    assert!(state(&app) == cleared, "deleted: {}", app.ui.status);

    let (mut app, id, path) = relinking_app("relink-stopped", true);
    replace_image(&mut app, id, &path);
    app.session.execute("file.close", &json!({})).unwrap();
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't relink to photo.png: the document was closed");

    let (mut app, id, path) = relinking_app("relink-stopped", true);
    let before = state(&app);
    app.run("links.relink", json!({"ids": [id], "path": path})).unwrap();
    assert!(app.placing.pending.is_empty() && state(&app) != before, "automation relinks at once");
}

/// An [`app`] with a picture placed linked whose file, in the folder of `test`, then holds another
/// picture → the app, the image's id and the file's path.
fn updating_app(test: &str, background: bool) -> (VectorcraftApp, u64, String) {
    let mut app = app(background);
    let path = saved(test, "photo.png", &picture(Png, 20, 10));
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    (app, id, saved(test, "photo.png", &picture(Png, 30, 30)))
}

/// The pixel width of image `id`.
fn pixel_width(app: &VectorcraftApp, id: u64) -> u32 {
    match &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Image(im) => im.width,
        _ => panic!("an image"),
    }
}

/// While the file of a recorded Update Link is read, Stop is refused and the recording goes on. The action gets
/// the step, and Stop then ends the recording.
#[test]
fn a_recording_does_not_stop_before_the_file_of_its_command_is_read() {
    use crate::panels::actions::{START_RECORDING, STILL_READING, STOP_RECORDING};

    if !crate::testing::in_own_process("placing::tests::a_recording_does_not_stop_before_the_file_of_its_command_is_read") {
        return;
    }
    let (mut app, id, _) = updating_app("update-recorded", true);
    app.run(START_RECORDING, json!({})).unwrap();
    crate::menus::invoke(&mut app, "links.update", json!({ "ids": [id] }));
    assert_eq!(app.placing.pending.len(), 1);
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap_err().to_string(), STILL_READING);
    assert!(app.ui.recording.is_some(), "the recording goes on");
    wait(&mut app);
    placed(&mut app);
    assert_eq!(pixel_width(&app, id), 30);
    app.run(STOP_RECORDING, json!({})).unwrap();
    assert!(app.ui.recording.is_none());
    let recorded: Vec<&str> = app.ui.actions.actions().last().unwrap().steps.iter().map(|step| step.command.as_str()).collect();
    assert_eq!(recorded, ["links.update"]);
}

/// OK of the question about modified links for image `id`.
fn ok_update_question(app: &mut VectorcraftApp, id: u64) {
    crate::dialogs::confirm::ask_in_document(app, "Update Modified Links", "", "links.update", json!({ "ids": [id] }));
    let question = open_dialogs(app).last().unwrap().id;
    answer_dialog(app, question, &[], true);
}

/// Update Link in the Links panel, `links.update` from a menu and OK of the question about modified links
/// read and decode the file off the UI thread, then update as at once, in one undo step.
#[test]
fn a_file_is_read_off_the_ui_thread_to_update_a_link() {
    if !crate::testing::in_own_process("placing::tests::a_file_is_read_off_the_ui_thread_to_update_a_link") {
        return;
    }
    type Update = fn(&mut VectorcraftApp, u64);
    let ways: [Update; _] = [
        |app, id| crate::panels::links::update(app, vec![id]),
        |app, id| crate::menus::invoke(app, "links.update", json!({ "ids": [id] })),
        ok_update_question,
    ];
    for (n, update) in ways.into_iter().enumerate() {
        let (mut at_once, id, _) = updating_app("update", false);
        update(&mut at_once, id);
        assert!(at_once.placing.pending.is_empty(), "way {n}");
        assert_eq!(pixel_width(&at_once, id), 30, "way {n}: updated at once");

        let (mut app, id, path) = updating_app("update", true);
        let before = state(&app);
        update(&mut app, id);
        assert_eq!((app.placing.pending.len(), app.ui.status.as_str()), (1, "Updating photo.png…"), "way {n}");
        assert!(state(&app) == before, "way {n}: nothing is updated until the file is read");
        wait(&mut app);
        // The command does not read the file again: it holds no picture any more.
        std::fs::write(&path, b"no picture").unwrap();
        placed(&mut app);
        assert!(!app.ui.status.starts_with("Updating"), "way {n}: {}", app.ui.status);
        assert!(state(&app).0 == state(&at_once).0, "way {n}: updated as at once");
        assert_eq!(state(&app).2, before.2 + 1, "way {n}: one undo step");
    }
}

/// An update that is canceled, or whose image is deleted or relinked or document closed while its file is
/// read, updates nothing. `links.update` from automation runs at once.
#[test]
fn an_update_stopped_while_its_file_is_read_changes_nothing() {
    let (mut app, id, _) = updating_app("update-stopped", true);
    let before = state(&app);
    crate::panels::links::update(&mut app, vec![id]);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    poll(&mut app);
    assert!(state(&app) == before && app.ui.status.is_empty(), "canceled: {}", app.ui.status);

    let other = saved("update-other", "other.png", &picture(Png, 50, 40));
    crate::panels::links::update(&mut app, vec![id]);
    app.run("links.relink", json!({"ids": [id], "path": other})).unwrap();
    let relinked = state(&app);
    settled(&mut app);
    assert!(state(&app) == relinked, "relinked: {}", app.ui.status);

    crate::panels::links::update(&mut app, vec![id]);
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    let cleared = state(&app);
    settled(&mut app);
    assert!(state(&app) == cleared, "deleted: {}", app.ui.status);

    let (mut app, id, _) = updating_app("update-stopped", true);
    crate::panels::links::update(&mut app, vec![id]);
    app.session.execute("file.close", &json!({})).unwrap();
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't update photo.png: the document was closed");

    let (mut app, id, _) = updating_app("update-stopped", true);
    app.run("links.update", json!({"ids": [id]})).unwrap();
    assert!(app.placing.pending.is_empty(), "automation updates at once");
    assert_eq!(pixel_width(&app, id), 30);
}

/// The notes an open left in the status bar show again after OK of the question about modified links: once
/// the image is updated, when it was deleted meanwhile, and when the read is canceled. A failure shows
/// instead of them.
#[test]
fn the_open_notes_show_again_after_the_question_about_modified_links() {
    type End = fn(&mut VectorcraftApp, u64);
    let ends: [(&str, End, bool, u32); _] = [
        ("updated", |app, _| placed(app), true, 30),
        (
            "deleted",
            |app, id| {
                app.run("edit.clear", json!({"ids": [id]})).unwrap();
                settled(app);
                app.run("edit.undo", json!({})).unwrap();
            },
            true,
            20,
        ),
        ("canceled", |app, _| assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1), true, 20),
        (
            "failed",
            |app, _| {
                app.placing.pending[0].ready = Some(Err("no such file".into()));
                poll(app);
            },
            false,
            20,
        ),
    ];
    for (what, end, shown_again, width) in ends {
        let (mut app, id, _) = updating_app(&format!("update-notes-{what}"), true);
        crate::io::show_opened(&mut app, None, vec!["a note".into(), "another note".into()]);
        let opened = (app.ui.status.clone(), app.ui.status_notes.clone());
        let left = Some((app.ui.status.clone(), app.ui.status_sets));
        assert_eq!(opened.1.as_ref().map(|(_, notes)| notes.len()), Some(2), "{what}: the open left notes");
        ok_update_question(&mut app, id);
        assert_eq!(app.ui.status, "Updating photo.png…", "{what}");
        end(&mut app, id);
        assert!(app.placing.pending.is_empty(), "{what}");
        if shown_again {
            assert_eq!((app.ui.status.clone(), app.ui.status_notes.clone()), opened, "{what}");
            // What showed them first can still clear them.
            crate::io::clear_notes_left(&mut app, left);
            assert_eq!(app.ui.status, "", "{what}: cleared");
        } else {
            assert_eq!(app.ui.status, "no such file", "{what}");
        }
        assert_eq!(pixel_width(&app, id), width, "{what}");
    }
}

/// The notes of a Copy do not show again after the question about modified links when a later Copy, which left none,
/// was made while the file was read: neither after the update nor after a cancel.
#[test]
fn notes_of_an_earlier_copy_do_not_show_again_after_an_update() {
    type End = fn(&mut VectorcraftApp);
    let ends: [(End, u32); _] = [(placed, 30), (|app| assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1), 20)];
    for (n, (end, width)) in ends.into_iter().enumerate() {
        for noted_between in [false, true] {
            let (mut app, id, _) = updating_app(&format!("update-copy-notes-{n}-{noted_between}"), true);
            crate::sysclip::show_copy_notes(&mut app, false, vec!["a note".into(), "another note".into()]);
            assert!(app.ui.status_notes.is_some(), "the copy left notes");
            ok_update_question(&mut app, id);
            if noted_between {
                crate::sysclip::show_copy_notes(&mut app, false, vec!["a newer note".into()]);
            }
            crate::sysclip::show_copy_notes(&mut app, false, vec![]);
            end(&mut app);
            assert!(app.placing.pending.is_empty(), "end {n}");
            assert_eq!((app.ui.status.as_str(), pixel_width(&app, id)), ("", width), "end {n}, noted between: {noted_between}");
        }
    }
}

/// The startup script notes that show again after an update of a link keep the script's name as it is in a translated
/// interface.
#[test]
fn startup_notes_that_show_again_after_an_update_keep_the_script_s_name() {
    use crate::i18n::LangExt as _;

    let (mut app, id, _) = updating_app("update-startup-notes", true);
    let failed = json!({"name": "script file read refused: demo.js", "error": "line 1, column 1: SyntaxError (syntax)"});
    crate::script_runs::reply_notes(&mut app, &json!({"failed": [failed]}));
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let translated = |app: &VectorcraftApp| -> Vec<Option<String>> {
        app.ui.status_startup_note_text.iter().map(|text| text.as_ref().map(|text| text.localized(swedish, &app.ui.status))).collect()
    };
    let (note, before) = (app.ui.status.clone(), translated(&app));
    assert_eq!(before.iter().map(Option::is_some).collect::<Vec<_>>(), [true]);
    ok_update_question(&mut app, id);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    assert_eq!(app.ui.status, note);
    assert_eq!(translated(&app), before);
}

/// An image that automation updated from a newer file while Update Link read the earlier one keeps the
/// newer pixels: the file is read again off the UI thread first.
#[test]
fn a_link_updated_while_its_file_is_read_is_read_again_off_the_ui_thread() {
    let (mut app, id, _) = updating_app("update-again", true);
    crate::panels::links::update(&mut app, vec![id]);
    wait(&mut app);
    saved("update-again", "photo.png", &picture(Png, 40, 40));
    app.run("links.update", json!({"ids": [id]})).unwrap();
    let p = &mut app.placing.pending[0];
    p.ready = p.done.try_recv().ok();
    assert!(decode_again(&mut app), "the file is read again on the thread that reads placed files");
    wait(&mut app);
    let p = &mut app.placing.pending[0];
    p.ready = p.done.try_recv().ok();
    assert!(p.ready.as_ref().is_some_and(Result::is_ok), "the file was read");
    assert!(!decode_again(&mut app), "it is read again once");
    placed(&mut app);
    assert_eq!((pixel_width(&app, id), app.ui.status.as_str()), (40, "Updated 1 image"));
}

/// Waits for a look at the linked files of the active document and lets the app take what it found.
fn look(app: &mut VectorcraftApp) {
    app.session.start_link_scan();
    app.session.wait_link_scan();
    let ctx = app.ui_ctx.clone().unwrap();
    app.tick_link_updates(&ctx, 0.0);
}

/// [`updating_app`] with Update Links set to `update_links`, which looked at the file before it changed.
fn watching_app(test: &str, update_links: &str) -> (VectorcraftApp, u64) {
    let mut app = app(true);
    app.run("prefs.set", json!({"key": "updateLinks", "value": update_links})).unwrap();
    let path = saved(test, "photo.png", &picture(Png, 20, 10));
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    // The first look only remembers the file. The app starts another one when it takes the first.
    look(&mut app);
    look(&mut app);
    assert!(app.session.link_scan.is_none() && app.placing.idle());
    saved(test, "photo.png", &picture(Png, 30, 30));
    app.status("Ready");
    (app, id)
}

/// Waits for each read of changed linked files in turn and polls once it is done, until none is left.
fn updated(app: &mut VectorcraftApp) {
    while !app.placing.updates.is_empty() {
        let waiting = app.placing.updates.len();
        wait_update(app);
        poll(app);
        assert!(app.placing.updates.len() < waiting, "the files that were read are taken");
    }
}

/// Keeps the thread that reads the changed linked files of the active document busy, as a file on a slow drive
/// does, until what it returns is dropped.
fn hold_updates(app: &mut VectorcraftApp) -> std::sync::mpsc::Sender<()> {
    let ((started, busy), (free, freed)) = (channel(), channel::<()>());
    let hold = Box::new(move |_: &Lane| {
        let _ = started.send(());
        let _ = freed.recv();
    });
    let doc = app.session.doc().unwrap().uid;
    app.placing.update_lane(doc).push(&*app.jobs(), "vectorcraft-place", hold);
    busy.recv().unwrap();
    free
}

/// A changed linked file that takes long to read does not hold up a Place, an Update Link or a Replace Image. The
/// update then leaves out the image that was linked to another file meanwhile.
#[test]
fn a_slow_read_of_a_changed_file_holds_up_nothing_the_user_starts() {
    let (mut app, id) = watching_app("changed-slow", "automatically");
    let free = hold_updates(&mut app);
    look(&mut app);
    let path = saved("changed-slow", "placed.png", &picture(Png, 8, 8));
    start(&mut app, &json!({"path": path}), false).unwrap();
    let names: Vec<&str> = app.placing.reads().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["placed.png", "photo.png"]);
    placed(&mut app);
    let new = app.session.doc().unwrap().selection.objects[0].0;
    assert_eq!((pixel_width(&app, new), pixel_width(&app, id)), (8, 20), "{}", app.ui.status);
    assert!(updates_changed(&app), "the changed file is still being read");
    drop(free);
    updated(&mut app);
    assert_eq!(pixel_width(&app, id), 30);

    let (mut app, id) = watching_app("changed-slow-links", "automatically");
    let free = hold_updates(&mut app);
    look(&mut app);
    crate::panels::links::update(&mut app, vec![id]);
    placed(&mut app);
    assert_eq!((pixel_width(&app, id), app.ui.status.as_str()), (30, "Updated 1 image"));
    let other = saved("changed-slow-links", "other.png", &picture(Png, 5, 5));
    replace_image(&mut app, id, &other);
    placed(&mut app);
    assert_eq!(pixel_width(&app, id), 5, "{}", app.ui.status);
    assert!(updates_changed(&app), "the changed file is still being read");
    let relinked = state(&app);
    drop(free);
    updated(&mut app);
    assert!(state(&app) == relinked, "the image keeps the link it was given: {}", app.ui.status);
}

/// Waits for the read of the changed linked files and keeps its result back → what lets it arrive.
fn keep_back(app: &mut VectorcraftApp) -> impl FnOnce() + use<> {
    wait_update(app);
    let (arrives, done) = channel();
    let read = std::mem::replace(&mut app.placing.updates[0].done, done).recv().unwrap();
    move || assert!(arrives.send(read).is_ok())
}

/// A `links.update` from automation goes ahead of an older read of a changed file as an Update Link does, also when
/// it finds the file as the document has it. The next look then finds nothing to read.
#[test]
fn a_links_update_from_automation_goes_ahead_of_an_older_read_of_a_changed_file() {
    for (test, names_image) in [("changed-update-ids", true), ("changed-update-all", false)] {
        let (mut app, id) = watching_app(test, "automatically");
        look(&mut app);
        let arrive = keep_back(&mut app);
        // The named image gets a new content. Otherwise the file is what the document has.
        let (width, params, read) = if names_image { (25, json!({"ids": [id]}), json!([id])) } else { (20, json!({}), json!([])) };
        saved(test, "photo.png", &picture(Png, width, 10));
        assert_eq!(app.run("links.update", params).unwrap()["updated"], read, "{test}");
        let shown = state(&app);
        assert_eq!(pixel_width(&app, id), width, "{test}");
        arrive();
        updated(&mut app);
        assert!(state(&app) == shown, "{test}: the older picture is not shown: {}", app.ui.status);
        look(&mut app);
        assert!(app.placing.idle() && state(&app) == shown, "{test}: the file is not read again");
    }
}

/// A slow read of a changed file in one document does not hold up the update of another document.
#[test]
fn a_slow_read_of_a_changed_file_holds_up_no_other_document() {
    let test = "changed-two-documents";
    let (mut app, first) = watching_app(test, "automatically");
    let held = app.session.doc().unwrap().uid;
    let free = hold_updates(&mut app);
    look(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let path = saved(test, "second.png", &picture(Png, 8, 8));
    let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    look(&mut app);
    saved(test, "second.png", &picture(Png, 9, 9));
    look(&mut app);
    let doc = app.session.doc().unwrap().uid;
    let (lane, held) = (app.placing.update_lane(doc), app.placing.update_lane(held));
    assert!(!lane.is_same(&held), "the second document does not wait for the thread that is held");
    wait_read(app.placing.updates.iter_mut().find(|p| p.doc == doc).unwrap(), &lane);
    poll(&mut app);
    assert_eq!((pixel_width(&app, second), app.placing.updates.len()), (9, 1));

    drop(free);
    updated(&mut app);
    let behind = app.session.documents().iter().position(|st| st.uid != doc).unwrap();
    app.session.set_active(behind);
    look(&mut app);
    updated(&mut app);
    assert_eq!(pixel_width(&app, first), 30);
}

/// An image whose own file went away, with a file of its name beside the document that a look saw before it
/// changed → the app, the image and the folder of the own file ([`saved`]).
fn away_app(test: &str) -> (VectorcraftApp, u64, String) {
    let mut app = app(true);
    app.run("prefs.set", json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let (small, own_folder, beside_folder) = (picture(Png, 20, 10), format!("changed-back-own-{test}"), format!("changed-back-beside-{test}"));
    let own = saved(&own_folder, "photo.png", &small);
    let id = app.run("file.place", json!({"path": own})).unwrap()["ids"][0].as_u64().unwrap();
    let beside = saved(&beside_folder, "photo.png", &small);
    app.session.doc_mut().unwrap().path = Some(beside.replace("photo.png", "art.vectorcraft"));
    std::fs::remove_file(&own).unwrap();
    look(&mut app);
    look(&mut app);
    saved(&beside_folder, "photo.png", &picture(Png, 30, 30));
    (app, id, own_folder)
}

/// The own file of a link comes back while the changed file found beside the document is read. The read then leaves
/// the image out, also when nothing holds the update up.
#[test]
fn a_file_that_comes_back_during_the_read_leaves_its_image_out() {
    use vectorcraft_engine::link_watch::LinkLook;
    let (mut app, id, own_folder) = away_app("read");
    app.session.start_link_scan();
    app.session.wait_link_scan();
    let Some(LinkLook::Update(changed)) = app.session.poll_link_look() else { panic!("the look finds the change") };
    let (job, follow) = app.session.read_changed_links(&changed).unwrap();
    let read = read_followed(follow, |objects| {
        assert_eq!(*objects, BTreeSet::from([id]), "the link leads to the file beside the document");
        let read = job.read();
        saved(&own_folder, "photo.png", &picture(Png, 20, 10));
        read
    });
    let Ok(Read::Changed(_, followed)) = read else { panic!("the file beside the document is read") };
    assert!(followed.objects().is_empty());
}

/// A link's file is away and one of its name beside the document is read for its change. The own file comes back
/// while an open question or a script holds the update up. The image then keeps its link and content.
#[test]
fn a_file_that_comes_back_while_an_update_waits_keeps_its_link() {
    type Step = fn(&mut VectorcraftApp);
    let ask: Step = |app| crate::dialogs::confirm::ask(app, "Keep this question", "", "select.none", json!({}));
    let run_script: Step = |app| {
        app.session.script_frames = true;
        app.session.execute("script.run", &json!({"source": "while (true) {}"})).unwrap();
    };
    let end_script: Step = |app| assert!(app.session.script_abandon());
    for (name, hold, release) in [("question", ask, cancel_top as Step), ("script", run_script, end_script)] {
        let (mut app, id, own_folder) = away_app(name);
        look(&mut app);
        assert_eq!(app.placing.updates.len(), 1, "{name}");
        wait(&mut app);
        hold(&mut app);
        app.poll_finished_work();
        assert_eq!(app.placing.updates.len(), 1, "{name}: the update waits");
        saved(&own_folder, "photo.png", &picture(Png, 20, 10));
        release(&mut app);
        let before = state(&app);
        poll(&mut app);
        updated(&mut app);
        assert!(state(&app) == before, "{name}: {}", app.ui.status);
        assert_eq!(pixel_width(&app, id), 20, "{name}");
    }
}

/// What was read of a changed file does not replace what a later Update Link shows, also when the file is by then
/// what it was before the change. The other files read with it are still updated, and the next look does not read the
/// file again.
#[test]
fn an_update_link_goes_ahead_of_an_older_read_of_a_changed_file() {
    let test = "changed-superseded";
    let (mut app, id) = watching_app(test, "automatically");
    look(&mut app);
    let arrive = keep_back(&mut app);
    saved(test, "photo.png", &picture(Png, 20, 10));
    crate::panels::links::update(&mut app, vec![id]);
    placed(&mut app);
    let shown = state(&app);
    assert_eq!((pixel_width(&app, id), app.ui.status.as_str()), (20, "Updated 1 image"));
    arrive();
    updated(&mut app);
    assert!(state(&app) == shown, "the older picture is not shown: {}", app.ui.status);

    let test = "changed-superseded-one";
    let (mut app, id) = watching_app(test, "automatically");
    let second = saved(test, "second.png", &picture(Png, 8, 8));
    let second = app.run("file.place", json!({"path": second})).unwrap()["ids"][0].as_u64().unwrap();
    look(&mut app);
    updated(&mut app);
    saved(test, "photo.png", &picture(Png, 40, 40));
    saved(test, "second.png", &picture(Png, 9, 9));
    look(&mut app);
    let arrive = keep_back(&mut app);
    saved(test, "photo.png", &picture(Png, 12, 12));
    crate::panels::links::update(&mut app, vec![id]);
    placed(&mut app);
    arrive();
    updated(&mut app);
    assert_eq!([id, second].map(|id| pixel_width(&app, id)), [12, 9]);
    let shown = state(&app);
    look(&mut app);
    assert!(app.placing.idle() && state(&app) == shown, "the file is not read again");

    // With both ready, the Update Link uses what it read.
    let (mut app, id) = watching_app("changed-both-ready", "automatically");
    look(&mut app);
    crate::panels::links::update(&mut app, vec![id]);
    wait(&mut app);
    wait_update(&mut app);
    poll(&mut app);
    assert!(app.placing.idle(), "neither file is read again");
    assert_eq!((pixel_width(&app, id), app.ui.status.as_str()), (30, "Updated 1 image"));

    let test = "changed-update-link-read-earlier";
    let (mut app, id) = watching_app(test, "automatically");
    crate::panels::links::update(&mut app, vec![id]);
    wait(&mut app);
    saved(test, "photo.png", &picture(Png, 40, 40));
    look(&mut app);
    wait_update(&mut app);
    poll(&mut app);
    assert_eq!(pixel_width(&app, id), 30);
    look(&mut app);
    updated(&mut app);
    assert_eq!(pixel_width(&app, id), 40);
}

/// Canceling a Place leaves the changed linked files that are read at the same time, and the image is updated.
#[test]
fn canceling_a_place_leaves_the_update_of_a_changed_file() {
    let (mut app, id) = watching_app("changed-cancel", "automatically");
    let free = hold_updates(&mut app);
    look(&mut app);
    let path = saved("changed-cancel", "placed.png", &picture(Png, 8, 8));
    start(&mut app, &json!({"path": path}), false).unwrap();
    let before = state(&app);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    assert_eq!((app.placing.pending.len(), app.placing.updates.len()), (0, 1));
    assert!(can_cancel(&app) && state(&app) == before);
    drop(free);
    updated(&mut app);
    assert_eq!(pixel_width(&app, id), 30);
    assert!(!can_cancel(&app));
}

/// A changed file that can't be read is tried again in every look, and only the first try shows as work in
/// progress. The next change of the file shows again after it was read.
#[test]
fn a_changed_file_that_stays_unreadable_shows_as_busy_once() {
    let test = "changed-unreadable";
    let (mut app, id) = watching_app(test, "automatically");
    let full = picture(Png, 30, 30);
    saved(test, "photo.png", &full[..16]);
    let try_once = |app: &mut VectorcraftApp| {
        look(app);
        assert_eq!(app.placing.updates.len(), 1, "the look finds the change");
        let ctx = app.ui_ctx.clone().unwrap();
        let listed = crate::control::inspect(app, &ctx)["placing"].clone();
        assert_eq!(listed, if app.placing.busy().count() == 1 { json!(["photo.png"]) } else { json!([]) });
        let shown = (app.placing.busy().count(), crate::opening::long_operation_busy(app));
        updated(app);
        shown
    };
    let tries = [try_once(&mut app), try_once(&mut app), try_once(&mut app)];
    assert_eq!(tries, [(1, true), (0, false), (0, false)]);
    assert_eq!(pixel_width(&app, id), 20);

    saved(test, "photo.png", &full);
    assert_eq!((try_once(&mut app), pixel_width(&app, id)), ((0, false), 30));
    saved(test, "photo.png", &picture(Png, 40, 40));
    assert_eq!((try_once(&mut app), pixel_width(&app, id)), ((1, true), 40));
}

/// Update Links: Automatically reads a file that changed on disk off the UI thread, without a message or the
/// progress window, then updates the image in one undo step. Update Changed Links from a menu does so
/// whatever the preference says, and at once from automation.
#[test]
fn a_file_changed_on_disk_is_read_off_the_ui_thread() {
    type Start = fn(&mut VectorcraftApp);
    let ways: [(&str, Start); _] = [("automatically", |_| {}), ("manually", |app| crate::menus::invoke(app, "links.updateChanged", json!({})))];
    for (update_links, start) in ways {
        let test = format!("changed-{update_links}");
        let (mut app, id) = watching_app(&test, update_links);
        let before = state(&app);
        start(&mut app);
        look(&mut app);
        assert_eq!((app.placing.updates.len(), app.ui.status.as_str()), (1, "Ready"), "{update_links}");
        assert!(!any_shown(&app) && updates_changed(&app), "{update_links}");
        assert!(state(&app) == before, "{update_links}: nothing is updated until the file is read");
        wait(&mut app);
        // The update does not read the file again: it holds no picture any more.
        saved(&test, "photo.png", b"no picture");
        updated(&mut app);
        assert_eq!((pixel_width(&app, id), app.ui.status.as_str()), (30, "Updated 1 linked file changed on disk"), "{update_links}");
        assert_eq!(state(&app).2, before.2 + 1, "{update_links}: one undo step");
    }

    let (mut app, id) = watching_app("changed-at-once", "manually");
    app.run("links.updateChanged", json!({})).unwrap();
    assert!(app.placing.idle());
    assert_eq!(pixel_width(&app, id), 30);
}

/// `links.updateChanged` from automation updates the images at once while the app reads their files. What the
/// app read is then not used, so there is one undo step.
#[test]
fn update_changed_links_from_automation_goes_ahead_of_a_read() {
    let (mut app, id) = watching_app("changed-ahead", "automatically");
    let before = state(&app);
    look(&mut app);
    assert_eq!(app.placing.updates.len(), 1);
    assert_eq!(app.run("links.updateChanged", json!({})).unwrap()["updated"], json!([id]));
    assert_eq!(pixel_width(&app, id), 30);
    updated(&mut app);
    look(&mut app);
    assert!(app.placing.idle());
    assert_eq!(state(&app).2, before.2 + 1, "one undo step");
}

#[test]
fn clearing_the_image_before_a_tick_skips_the_update() {
    let (mut app, id) = watching_app("changed-cleared", "automatically");
    app.session.start_link_scan();
    app.session.wait_link_scan();
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    let status = app.ui.status.clone();
    let undo_steps = state(&app).2;
    let ctx = app.ui_ctx.clone().unwrap();
    app.tick_link_updates(&ctx, 0.0);
    assert!(app.session.link_scan.is_none() && app.placing.idle());
    assert_eq!(app.ui.status, status);
    assert_eq!(state(&app).2, undo_steps);
}

#[test]
fn switching_to_manual_while_a_changed_file_is_read_skips_the_update() {
    let (mut app, id) = watching_app("changed-setting", "automatically");
    look(&mut app);
    assert_eq!(app.placing.updates.len(), 1);
    app.run("prefs.set", json!({"key": "updateLinks", "value": "manually"})).unwrap();
    updated(&mut app);
    assert_eq!(pixel_width(&app, id), 20);

    look(&mut app);
    assert!(app.placing.idle());
    assert_eq!(pixel_width(&app, id), 20);
    assert_eq!(app.ui.status, crate::dialogs::missing_links::changed_on_disk_status(1));
}

/// A changed file that was read for the place the document's links lead from is not used after Save As to
/// another folder. A look finds the change for the new place.
#[test]
fn a_changed_file_is_looked_for_again_after_save_as() {
    let (mut app, id) = watching_app("changed-moved", "automatically");
    look(&mut app);
    wait(&mut app);
    let moved = saved("changed-moved-to", "art.vectorcraft", b"");
    app.session.execute("file.saveAs", &json!({"path": moved})).unwrap();
    poll(&mut app);
    assert!(app.placing.idle());
    assert_eq!(pixel_width(&app, id), 20);
    look(&mut app);
    updated(&mut app);
    assert_eq!(pixel_width(&app, id), 30);
}

/// A changed file read while another document comes to the front leaves that one there. A look at the first
/// document finds the change again. After Cancel the link stays modified.
#[test]
fn a_changed_file_waits_for_its_document_to_be_in_front() {
    let (mut app, id) = watching_app("changed-behind", "automatically");
    let first = app.session.doc().unwrap().uid;
    look(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let front = app.session.doc().unwrap().uid;
    updated(&mut app);
    assert_eq!(app.session.doc().unwrap().uid, front);
    let behind = app.session.documents().iter().position(|st| st.uid == first).unwrap();
    app.session.set_active(behind);
    assert_eq!(pixel_width(&app, id), 20);
    look(&mut app);
    assert_eq!(app.placing.updates.len(), 1, "the look finds the change again");
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    look(&mut app);
    assert!(app.placing.idle(), "a canceled update is not tried again");
    assert_eq!(pixel_width(&app, id), 20);
}

/// Update Link of an image that was deleted while its file was read leaves the document in front that came
/// there meanwhile.
#[test]
fn a_read_without_targets_left_keeps_the_document_in_front() {
    let (mut app, id, _) = updating_app("update-behind", true);
    crate::panels::links::update(&mut app, vec![id]);
    app.run("edit.clear", json!({"ids": [id]})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let front = app.session.doc().unwrap().uid;
    placed(&mut app);
    assert_eq!(app.session.doc().unwrap().uid, front);
}

/// Replace Image of two images says that one was left out when it was linked to another file while the file
/// was read.
#[test]
fn a_relink_says_how_many_images_it_left_out() {
    let (mut app, first, path) = relinking_app("relink-counted", true);
    let second =
        app.run("file.place", json!({"path": saved("relink-second", "second.png", &picture(Png, 8, 8))})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::panels::links::replace(&mut app, vec![first, second]);
    picker.answer(&[&path]);
    crate::tests::picks::poll(&mut app, &ctx);
    let newer = saved("relink-left-out", "newer.png", &picture(Png, 5, 5));
    app.run("links.relink", json!({"ids": [first], "path": newer})).unwrap();
    placed(&mut app);
    assert_eq!([first, second].map(|id| pixel_width(&app, id)), [5, 30]);
    assert!(app.ui.status.starts_with("Replaced 1 image. 1 object was left out"), "{}", app.ui.status);
}

/// An image linked to another file while the file of a Replace Image, a Relink or a Relink to Folder is
/// read keeps that link. Of two relinks that are read one after the other, the one given last stays.
#[test]
fn a_relink_leaves_an_image_that_was_relinked_while_its_file_was_read() {
    if !crate::testing::in_own_process("placing::tests::a_relink_leaves_an_image_that_was_relinked_while_its_file_was_read") {
        return;
    }
    let newer = saved("relink-newer", "newer.png", &picture(Png, 5, 5));
    let link = |app: &mut VectorcraftApp, id: u64| app.run("links.info", json!({"id": id})).unwrap()["path"].as_str().unwrap().replace('\\', "/");
    let path_of = |path: &str| path.replace('\\', "/");
    type Relink = fn(&mut VectorcraftApp, u64, &str);
    let ways: [Relink; 3] = [replace_image, ok_relink, relink_to_its_folder];
    for (n, relink) in ways.into_iter().enumerate() {
        let (mut app, id, path) = relinking_app("relink-kept", true);
        relink(&mut app, id, &path);
        app.run("links.relink", json!({"ids": [id], "path": newer})).unwrap();
        let after = state(&app);
        placed(&mut app);
        assert!(state(&app) == after, "way {n}: {}", app.ui.status);
        assert_eq!(link(&mut app, id), path_of(&newer), "way {n}");
        // Relink to Folder can name the file it didn't find instead.
        assert!(n == 2 || app.ui.status.starts_with("Nothing was relinked"), "way {n}: {}", app.ui.status);

        let (mut app, id, path) = relinking_app("relink-kept", true);
        relink(&mut app, id, &path);
        replace_image(&mut app, id, &newer);
        assert_eq!(app.placing.pending.len(), 2, "way {n}");
        while !app.placing.pending.is_empty() {
            placed(&mut app);
        }
        assert_eq!(link(&mut app, id), path_of(&newer), "way {n}: the relink given last");
    }
}

/// The document is assigned another profile after a paste of another Craft app's objects was decoded
/// and before it runs. The document then has the profile the objects were copied with, so their colors
/// keep the numbers they were copied with. A conversion through the document's earlier profile changes them.
#[test]
fn a_decoded_paste_takes_the_color_profiles_the_document_has_when_it_runs() {
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("placing::tests::a_decoded_paste_takes_the_color_profiles_the_document_has_when_it_runs") {
        return;
    }
    let ink = json!({"c": 80, "m": 10, "y": 90, "k": 5});
    for (profiles, color) in [(json!({"rgb": cms::WIDE_GAMUT_RGB}), json!("#20e030")), (json!({"cmyk": cms::FOGRA51_CMYK}), ink)] {
        let (objects, copied) = objects_copied_in(&profiles, color);
        let (mut app, board) = board_app();
        *board.lock().unwrap() = vec![objects];
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        wait(&mut app);
        app.run("edit.assignProfile", profiles.clone()).unwrap();
        settled(&mut app);
        assert_eq!(selected_fill(&app), Some(copied), "{profiles}");
        assert!(app.placing.chains.is_empty(), "no paste waits");
    }
}

/// The same while the paste waits for its Swatch Conflict question, which can be asked again about the
/// colors converted for the document's new profiles.
#[test]
fn a_paste_waiting_on_its_question_takes_the_color_profiles_the_document_has_when_it_runs() {
    if !crate::testing::in_own_process("placing::tests::a_paste_waiting_on_its_question_takes_the_color_profiles_the_document_has_when_it_runs") {
        return;
    }
    let profiles = json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB});
    let (objects, copied) = objects_copied_in(&profiles, json!("#20e030"));
    let (mut app, board) = board_app();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    *board.lock().unwrap() = vec![objects];
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("edit.assignProfile", profiles).unwrap();
    answer_swatches(&mut app, true);
    settled(&mut app);
    if swatches_asked(&app) {
        answer_swatches(&mut app, true);
    }
    assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
    assert_eq!(selected_fill(&app), Some(copied));
}

/// A paste whose copy is decoded again after its question leaves the new copy on the internal clipboard,
/// for a later Paste that finds nothing on the system clipboard. Art put on the internal clipboard while
/// the question was open stays there.
#[test]
fn an_answered_paste_leaves_the_copy_it_decoded_again_on_the_internal_clipboard() {
    if !crate::testing::in_own_process("placing::tests::an_answered_paste_leaves_the_copy_it_decoded_again_on_the_internal_clipboard") {
        return;
    }
    let profiles = json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB});
    for newer in [false, true] {
        let (objects, copied) = objects_copied_in(&profiles, json!("#20e030"));
        let (mut app, board) = board_app();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        *board.lock().unwrap() = vec![objects];
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        if newer {
            app.run("clipboard.importSvg", json!({"svg": RED_SQUARE})).unwrap();
        }
        let before = app.session.clipboard.clone();
        app.run("edit.assignProfile", profiles.clone()).unwrap();
        answer_swatches(&mut app, true);
        settled(&mut app);
        if swatches_asked(&app) {
            answer_swatches(&mut app, true);
        }
        assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
        assert_eq!(selected_fill(&app), Some(copied), "newer: {newer}");
        if newer {
            assert_eq!(app.session.clipboard, before, "the newer art stays");
        } else {
            assert_eq!(app.session.clipboard.nodes[0].appearance.fill_paint().color(), Some(copied), "the copy decoded again stays");
        }
    }
}

/// Canceling a completed read discards its art but keeps its clipboard observation, even before
/// poll caches it. Unchanged or unreadable text and a newer Copy keep their failed-write record.
#[test]
fn canceling_a_completed_paste_keeps_clipboard_invalidation() {
    for cached in [false, true] {
        for newer_copy in [false, true] {
            // Changed text with art, changed text followed by a failed read, unchanged text, and
            // a read that fails before it can observe text.
            for outcome in 0..4 {
                let mut app = app(true);
                app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                app.run("edit.copy", json!({})).unwrap();
                let saved = app.field_paste_text().unwrap();
                assert_ne!(saved.as_deref(), Some("old text"));
                app.services.clipboard_read_later = Some(Box::new(move |_| {
                    let mut reads = 0;
                    Some(Box::new(move |_| {
                        reads += 1;
                        match (outcome, reads) {
                            (3, _) | (1, 2..) => Err("clipboard read failed".into()),
                            (2, _) => Ok(Some(Flavor::text("old text"))),
                            _ => Ok(Some(Flavor::text("different text"))),
                        }
                    }))
                }));
                crate::menus::invoke(&mut app, "edit.paste", json!({}));
                assert_eq!(app.placing.pending.len(), 1);
                wait(&mut app);
                if cached {
                    let question = crate::tests::picks::show_question(&mut app);
                    poll(&mut app);
                    assert!(app.placing.pending[0].ready.is_some());
                    crate::tests::picks::close_shown(&mut app, question);
                }
                if newer_copy {
                    app.run("edit.copy", json!({})).unwrap();
                    assert_eq!(app.field_paste_text().unwrap(), saved);
                }
                let before = state(&app);
                assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
                assert!(app.placing.pending.is_empty());
                poll(&mut app);
                assert!(state(&app) == before, "canceling pastes nothing and records no undo step");
                let expected = if outcome < 2 && !newer_copy { Some("old text".to_owned()) } else { saved };
                assert_eq!(app.field_paste_text().unwrap(), expected, "cached={cached}, newer_copy={newer_copy}, outcome={outcome}");
            }
        }
    }
}

/// Canceling during a clipboard read keeps its later observation without placing its result.
/// Unchanged text, unreadable text and a newer Copy preserve the failed-write record.
#[test]
fn canceling_an_in_flight_paste_keeps_clipboard_invalidation() {
    for disconnected in [false, true] {
        for newer_copy in [false, true] {
            // Changed text with art, changed text followed by a failed read, unchanged text, and
            // a read that fails before it can observe text.
            for outcome in 0..4 {
                let mut app = app(true);
                app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                app.run("edit.copy", json!({})).unwrap();
                let saved = app.field_paste_text().unwrap();
                assert_ne!(saved.as_deref(), Some("old text"));
                let (entered, started) = channel();
                let (resume, release) = channel();
                let release = Arc::new(Mutex::new(release));
                app.services.clipboard_read_later = Some(Box::new(move |_| {
                    let mut reads = 0;
                    let entered = entered.clone();
                    let release = release.clone();
                    Some(Box::new(move |_| {
                        reads += 1;
                        if reads == 1 {
                            entered.send(()).unwrap();
                            release.lock().unwrap().recv().unwrap();
                        }
                        match (outcome, reads) {
                            (3, _) | (1, 2..) => Err("clipboard read failed".into()),
                            (2, _) => Ok(Some(Flavor::text("old text"))),
                            _ => Ok(Some(Flavor::text("different text"))),
                        }
                    }))
                }));
                crate::menus::invoke(&mut app, "edit.paste", json!({}));
                assert_eq!(app.placing.pending.len(), 1);
                started.recv().unwrap();
                if newer_copy {
                    app.run("edit.copy", json!({})).unwrap();
                    assert_eq!(app.field_paste_text().unwrap(), saved);
                }
                let before = state(&app);
                assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
                assert!(app.placing.pending.is_empty());
                poll(&mut app);
                assert_eq!(app.placing.canceled_pastes.len(), 1, "an in-flight observation survives polling");
                resume.send(()).unwrap();
                let done = app.placing.canceled_pastes.pop().unwrap();
                let result = done.recv().unwrap();
                let (tx, done) = channel();
                if !disconnected {
                    tx.send(result).unwrap();
                }
                drop(tx);
                app.placing.canceled_pastes.push(done);
                app.status("Another message");
                poll(&mut app);
                assert!(app.placing.canceled_pastes.is_empty());
                assert_eq!(app.ui.status, "Another message");
                assert!(state(&app) == before, "canceling pastes nothing and records no undo step");
                let expected = if outcome < 2 && !newer_copy && !disconnected { Some("old text".to_owned()) } else { saved };
                assert_eq!(app.field_paste_text().unwrap(), expected, "disconnected={disconnected}, newer_copy={newer_copy}, outcome={outcome}");
            }
        }
    }
}

/// A Paste the user gives decodes another app's bitmap off the UI thread: a BMP as
/// `clipboard.importImage` reads it, and a bitmap the host converts to PNG (Windows'
/// device-independent bitmap, Linux's image) converted there too. Until then the document is
/// unchanged, and the status bar and the busy cursor show the paste; then it is pasted as at
/// once, where the view was centered when the paste was given: the same object, selection, undo
/// step and internal clipboard. `edit.paste` from MCP and scripts reads it at once.
#[test]
fn a_bitmap_the_user_pastes_is_read_off_the_ui_thread() {
    let bmp = Flavour { mime: "image/bmp", data: picture(Bmp, 300, 200) };
    let png = Flavour { mime: PNG, data: picture(Png, 300, 200) };
    for (bitmap, converts) in [(bmp, false), (png, true)] {
        for id in ["edit.paste", "edit.pasteInPlace"] {
            let (mut at_once, _) = pasting_app(false, Some(bitmap.clone()), None, converts);
            crate::menus::invoke(&mut at_once, id, json!({}));
            let (mut app, _) = pasting_app(true, Some(bitmap.clone()), None, converts);
            crate::menus::invoke(&mut app, id, json!({}));
            // The view moves before the bitmap is read.
            app.view_mut().unwrap().center = craft_geom::Point::new(40.0, 30.0);
            placed(&mut app);
            assert!(state(&app) == state(&at_once), "{} {id}: pasted where the view was", bitmap.mime);
        }
        let (mut at_once, _) = pasting_app(false, Some(bitmap.clone()), None, converts);
        crate::menus::invoke(&mut at_once, "edit.paste", json!({}));
        let (mut app, thread) = pasting_app(true, Some(bitmap.clone()), None, converts);
        let before = state(&app);
        app.placing.for_user = true;
        let r = app.run("edit.paste", json!({}));
        app.placing.for_user = false;
        assert_eq!(r, Ok(json!({"background": true, "status": "Pasting…"})), "{}", bitmap.mime);
        assert_eq!(app.ui.status, "Pasting…");
        assert!(crate::opening::long_operation_busy(&app));
        assert!(state(&app) == before, "{}: nothing is pasted until the bitmap is read", bitmap.mime);
        placed(&mut app);
        assert!(state(&app) == state(&at_once), "{}: pasted as at once", bitmap.mime);
        assert!(app.session.clipboard == at_once.session.clipboard, "{}", bitmap.mime);
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        if converts {
            assert_eq!(thread.lock().unwrap().as_deref(), Some("vectorcraft-place"));
        }
        // From the menu or the keys too.
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        placed(&mut app);
        // MCP and scripts: at once.
        let r = app.run("edit.paste", json!({})).unwrap();
        assert!(r["ids"].is_array() && app.placing.pending.is_empty(), "{r}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
    }
}

/// A bitmap that can't be decoded reports as at once and pastes nothing. A picture the host can't
/// read (`fails`) reports the same and pastes nothing either, not the square copied here, and
/// records no undo step; with its address beside it, the address pastes as text. A read that finds
/// nothing from another app pastes the internal clipboard as it is. Each as at once.
#[test]
fn a_pasted_bitmap_that_cant_be_read_off_the_ui_thread_reports_as_at_once() {
    let url = "https://example.com/images/cat.png";
    let not_a_picture = Some(Flavour { mime: PNG, data: b"not a picture".to_vec() });
    let cases = [(not_a_picture, None, false, false), (None, None, true, false), (None, None, true, true), (None, Some(url), true, true)];
    for (bitmap, text, converts, fails) in cases {
        let (mut at_once, _) = pasting_app(false, bitmap.clone(), text, converts);
        let (mut app, _) = pasting_app(true, bitmap.clone(), text, converts);
        let mut before = vec![];
        for app in [&mut at_once, &mut app] {
            let held = text.map(|t| Flavour { mime: TEXT, data: t.as_bytes().to_vec() });
            let clip = OtherApps { bitmap: bitmap.clone(), text: held, converts, fails, thread: Arc::new(Mutex::new(None)), holds: vec![] };
            app.clipboard = Clipboard::new(clip);
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run("edit.copy", json!({})).unwrap();
            let copied = app.session.clipboard.clone();
            let (doc, selection, undo, _) = state(app);
            before.push((doc, selection, undo));
            crate::menus::invoke(app, "edit.paste", json!({}));
            assert_eq!(app.placing.pending.len(), usize::from(app.placing.off_the_ui_thread));
            placed(app);
            if fails && text.is_none() {
                assert!(app.session.clipboard == copied, "the internal clipboard is kept");
            }
        }
        assert_eq!(app.ui.status, at_once.ui.status);
        assert!(state(&app) == state(&at_once), "text: {text:?}, converts: {converts}, fails: {fails}");
        let st = app.session.doc().unwrap();
        let pasted = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind);
        match (text, converts, fails) {
            (Some(_), _, _) => assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Text(_))), "the address is pasted as text"),
            (None, true, true) => {
                assert_eq!(app.ui.status, "Couldn't paste from the clipboard: what was copied could not be read");
                let (doc, selection, undo, _) = state(&app);
                assert!((doc, selection, undo) == before[1], "nothing is pasted and no undo step is recorded");
            }
            (None, true, false) => assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Path { .. })), "the copied square is pasted"),
            (None, false, _) => assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "{}", app.ui.status),
        }
    }
}

/// A system clipboard that another app holds open: every read is `Busy`, as on Windows while an app
/// that waits for the app that copied to render its data has the clipboard open.
struct Occupied;

impl ClipboardBackend for Occupied {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn has(&mut self, _: &[&str]) -> bool {
        true
    }
    fn read_later(&mut self, _: &[&str], _: u64) -> Result<Option<Later>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        later_as_try(self.read_later(mimes, limit))
    }
}

/// While another app holds the system clipboard open, Paste can't tell what it holds: the paste
/// fails with a message and pastes nothing, instead of pasting the art copied here before, which
/// a copy in another app may have replaced. A Paste the user gives says so too, and nothing waits
/// to be read.
#[test]
fn a_paste_while_another_app_holds_the_clipboard_open_says_so() {
    for (background, user) in [(false, false), (true, true)] {
        let mut app = app(background);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.clipboard = Clipboard::new(Occupied);
        app.run("edit.copy", json!({})).unwrap();
        crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
        assert!(!app.session.clipboard.is_empty());
        let before = state(&app);
        let busy = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
        if user {
            crate::menus::invoke(&mut app, "edit.paste", json!({}));
        } else {
            assert_eq!(app.run("edit.paste", json!({})), Err(busy.to_string()));
        }
        assert!(app.placing.pending.is_empty(), "user: {user}");
        assert_eq!(app.ui.status, busy, "user: {user}");
        assert!(state(&app) == before, "user: {user}: nothing is pasted");
    }
}

/// A Paste the user gives fails with a busy message and pastes nothing, not the art copied here
/// before, when the bitmap it asked for can't be made and another app copies a picture name and
/// holds the clipboard open during the follow-up bitmap request.
#[test]
fn a_busy_picture_request_after_an_unreadable_bitmap_leaves_the_document_unchanged() {
    let mut app = app(true);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    no_system_clipboard(&mut app);
    app.run("edit.copy", json!({})).unwrap();
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    assert!(!app.session.clipboard.is_empty());
    app.clipboard = Clipboard::new(PictureNameAfterTheBitmap { bitmap: None, bitmap_requested: false });
    let before = state(&app);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.");
    assert!(state(&app) == before, "nothing is pasted");
}

#[test]
fn a_failed_bitmap_paste_keeps_the_document_the_user_switched_to() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let (go, hold) = channel();
    let clip = OtherApps {
        bitmap: Some(Flavour { mime: PNG, data: b"not a picture".to_vec() }),
        text: None,
        converts: true,
        fails: false,
        thread: Arc::new(Mutex::new(None)),
        holds: vec![Some(hold)],
    };
    app.clipboard = Clipboard::new(clip);
    let first = app.session.doc().unwrap();
    let first = (first.doc.clone(), first.selection.objects.clone(), first.history.undo.len());
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let selected = app.run("shape.rectangle", json!({"x": 30, "y": 40, "width": 25, "height": 35})).unwrap()["id"].as_u64().unwrap();
    app.run("layer.new", json!({})).unwrap();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    let second = state(&app);
    let insertion = Insertion::of(&app);
    let clipboard = app.session.clipboard.clone();
    let view = app.view_mut().unwrap();
    (view.center, view.zoom, view.rotation, view.fitted) = (craft_geom::Point::new(70.0, 90.0), 2.0, 15.0, true);
    let view = *app.view().unwrap();
    assert!(go.send(()).is_ok());
    placed(&mut app);
    assert_eq!(app.session.active_index(), Some(1));
    assert!(state(&app) == second);
    assert!(Insertion::of(&app) == insertion);
    assert!(app.session.clipboard == clipboard);
    let current_view = app.view().unwrap();
    assert_eq!(
        (current_view.center, current_view.zoom, current_view.rotation, current_view.fitted),
        (view.center, view.zoom, view.rotation, view.fitted)
    );
    assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "{}", app.ui.status);
    assert!(app.session.set_active(0));
    let after = app.session.doc().unwrap();
    assert!(after.doc == first.0 && after.selection.objects == first.1 && after.history.undo.len() == first.2);
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
}

#[test]
fn a_paste_queued_after_a_failed_bitmap_uses_the_original_selection() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        let source = app.run("shape.rectangle", json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        let rect = |app: &mut VectorcraftApp, x: u32| {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let (a, b, c) = (rect(&mut app, 10), rect(&mut app, 40), rect(&mut app, 70));
        app.run("select.set", json!({"ids": [b]})).unwrap();
        let (go, hold) = channel();
        app.clipboard = Clipboard::new(OtherApps {
            bitmap: Some(Flavour { mime: PNG, data: b"not a picture".to_vec() }),
            text: None,
            converts: true,
            fails: false,
            thread: Arc::new(Mutex::new(None)),
            holds: vec![Some(hold)],
        });
        crate::menus::invoke(&mut app, id, json!({}));
        no_system_clipboard(&mut app);
        crate::menus::invoke(&mut app, id, json!({}));
        assert_eq!(app.placing.pending.len(), 2, "{id}: both pastes wait");
        assert_eq!(app.placing.chains.len(), 1, "{id}: the second paste joined the first");
        app.run("select.set", json!({"ids": [if id.ends_with("Front") { a } else { c }]})).unwrap();
        assert!(go.send(()).is_ok());
        placed(&mut app);
        let st = app.session.doc().unwrap();
        let selected = st.selection.objects[0];
        let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let expected = if id.ends_with("Front") {
            vec![NodeId(source), NodeId(a), NodeId(b), selected, NodeId(c)]
        } else {
            vec![NodeId(source), NodeId(a), selected, NodeId(b), NodeId(c)]
        };
        assert_eq!(order, expected, "{id}: the internal paste stays beside the original anchor");
        assert!(matches!(st.doc.node(selected).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Path { .. })), "{id}");
        assert!(app.session.clipboard == clipboard, "{id}: the failed bitmap did not replace the clipboard");
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "{id}: the queue was released");
    }
}

/// A Copy made while a pasted bitmap is read keeps the internal clipboard it made, and a paste
/// whose document was closed meanwhile pastes nothing, with a message.
#[test]
fn a_copy_or_a_close_while_a_pasted_bitmap_is_read() {
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let (mut app, _) = pasting_app(true, bitmap.clone(), None, true);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let copied = app.session.clipboard.clone();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(pasted.kind, vectorcraft_doc::NodeKind::Image(_)), "the bitmap is pasted");
    assert!(app.session.clipboard == copied, "the copy stays on the internal clipboard");
    // A bitmap that can't be converted pastes the internal clipboard as it was when the paste
    // was given, and the later copy stays on it.
    let (mut app, _) = pasting_app(true, None, None, true);
    let square = |app: &mut VectorcraftApp, x: u32| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
    };
    square(&mut app, 10);
    let first = app.session.clipboard.clone();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    square(&mut app, 200);
    let second = app.session.clipboard.clone();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.doc.node(st.selection.objects[0]).and_then(|n| n.geometric_bounds()).map(|b| b.x0);
    assert!(first != second && pasted == Some(10.0), "the first copy is pasted: {pasted:?}");
    assert!(app.session.clipboard == second, "the later copy stays on the internal clipboard");
    let (mut app, _) = pasting_app(true, bitmap, None, true);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.session.execute("file.close", &json!({})).unwrap();
    let left = state(&app);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in was closed");
    assert!(state(&app) == left, "the other document is unchanged");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste waits");
}

#[test]
fn deferred_fallback_keeps_its_swatch_dialog_art_and_later_copy() {
    for confirm in [true, false] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let requested = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        let newer = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let copied = app.session.clipboard.clone();
        assert!(requested != copied);
        placed(&mut app);
        assert!(swatches_asked(&app));
        assert!(app.session.clipboard == copied);
        let latest = app.run("shape.rectangle", json!({"x": 250, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let latest_copy = app.session.clipboard.clone();
        if confirm {
            answer_swatches(&mut app, true);
            assert!(open_dialogs(&app).is_empty());
            let st = app.session.doc().unwrap();
            let pasted = st.doc.node(st.selection.objects[0]).unwrap();
            assert_eq!(pasted.geometric_bounds().unwrap().x0, 10.0);
            assert_eq!(pasted.appearance.fill_paint().color(), Some(vectorcraft_color::Color::from_hex("#ff0000").unwrap()));
        } else {
            answer_swatches(&mut app, false);
            assert!(open_dialogs(&app).is_empty());
            assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
        }
        assert!(app.session.clipboard == latest_copy);
        app.run("edit.pasteInPlace", json!({})).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().x0, 250.0);
        assert!(st.doc.node(NodeId(newer)).is_some() && st.doc.node(NodeId(latest)).is_some());
    }
}

#[test]
fn a_synchronous_paste_replaces_a_deferred_swatch_dialog() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let first = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [first], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("swatch.new", json!({"name": "Other", "color": "#ffff00", "global": true})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Other", "color": "#00ff00", "global": true})).unwrap();
    let second = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [second], "swatch": "Other"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.session.set_active(1);
    app.sync_views();
    let ctx = app.ui_ctx.clone().unwrap();
    let result = crate::control::handle(
        &mut app,
        &ctx,
        &craft::automation::ControlRequest::new("engine.execute", json!({"command": "edit.pasteInPlace", "params": {}})).0,
    );
    let craft::automation::Reply::Done(result) = result else { panic!("expected command result") };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(open_dialogs(&app).len(), 1, "the paste's own question replaced the deferred one");
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().x0, 200.0);
    assert!(app.placing.chains.is_empty());
}

#[test]
fn a_find_font_dialog_releases_a_deferred_swatch_paste_before_queued_work() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let requested = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let anchor = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [anchor]})).unwrap();
        crate::menus::invoke(&mut app, id, json!({}));
        crate::menus::invoke(&mut app, id, json!({}));
        poll_read(&mut app);
        assert!(!open_dialogs(&app).is_empty(), "the first paste asks its question");
        assert!(swatches_asked(&app));
        assert_eq!(app.placing.pending.len(), 1);
        let later = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let newer = app.session.clipboard.clone();
        assert!(requested != newer);
        let ctx = app.ui_ctx.clone().unwrap();
        let result = crate::control::handle(
            &mut app,
            &ctx,
            &craft::automation::ControlRequest::new("engine.execute", json!({"command": "type.findFont", "params": {}})).0,
        );
        let craft::automation::Reply::Done(result) = result else { panic!("expected command result") };
        assert_eq!(result["ok"], true, "{result}");
        assert!(top_dialog(&app).is_some() && !swatches_asked(&app), "Find Font takes the window");
        assert!(app.placing.swatch_paste.is_none());
        assert_eq!(app.placing.chains.values().map(|ch| ch.waiting).collect::<Vec<_>>(), [1]);
        assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
        cancel_top(&mut app);
        placed(&mut app);
        assert!(swatches_asked(&app));
        answer_swatches(&mut app, true);
        assert!(open_dialogs(&app).is_empty());
        let st = app.session.doc().unwrap();
        let pasted_id = st.selection.objects[0];
        let pasted = st.doc.node(pasted_id).unwrap();
        assert_eq!(pasted.geometric_bounds().unwrap().x0, 10.0, "{id}");
        assert_eq!(pasted.appearance.fill_paint().color(), Some(vectorcraft_color::Color::from_hex("#ff0000").unwrap()));
        let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let anchor_pos = order.iter().position(|n| *n == NodeId(anchor)).unwrap();
        let pasted_pos = order.iter().position(|n| *n == pasted_id).unwrap();
        assert_eq!(pasted_pos, if id.ends_with("Front") { anchor_pos + 1 } else { anchor_pos - 1 }, "{id}");
        assert!(st.doc.node(NodeId(later)).is_some());
        assert!(app.session.clipboard == newer);
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
    }
}

#[test]
fn a_deferred_swatch_paste_rejects_a_changed_token_or_closed_document() {
    for close_document in [false, true] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        if close_document {
            app.session.execute("file.close", &json!({})).unwrap();
        } else {
            let result = crate::control::handle(
                &mut app,
                &crate::testing::ui_context(),
                &craft::automation::ControlRequest::new("ui.dialog.set", json!({"field": "__deferredPaste", "value": 999999})).0,
            );
            let craft::automation::Reply::Done(result) = result else { panic!("expected dialog result") };
            assert_ne!(result["ok"], true, "automation cannot set the paste the question hands back: {result}");
            crate::dialogs::swatch_conflict::defer(&app, 999999);
        }
        answer_swatches(&mut app, true);
        let error = &app.ui.status;
        assert!(
            error.contains(if close_document { "document it was pasted in was closed" } else { "deferred paste is no longer available" }),
            "{error}"
        );
        assert!(open_dialogs(&app).is_empty());
        assert!(app.placing.swatch_paste.is_none());
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
        assert!(app.session.clipboard == clipboard);
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.layers[0].children().unwrap().len(), if close_document { 1 } else { 0 });
    }
}

#[test]
fn a_deferred_swatch_paste_uses_its_original_layer() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    let first = app.session.doc().unwrap().doc.layers[0].id;
    let selected = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    placed(&mut app);
    assert!(swatches_asked(&app));
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.layer_containing(st.selection.objects[0]), Some(first));
    assert_eq!(st.current_layer(), Some(second));
}

/// A paste waiting for its Swatch Conflict dialog whose layer is locked before the dialog's OK
/// goes into the layer current at the OK, not into the topmost layer.
#[test]
fn a_deferred_swatch_paste_whose_layer_is_locked_meanwhile_uses_the_current_layer() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.new", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i)), Some(second));
}

#[test]
fn a_queued_paste_stacks_after_a_deferred_swatch_confirmation() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let anchor = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [anchor]})).unwrap();
        crate::menus::invoke(&mut app, id, json!({}));
        crate::menus::invoke(&mut app, id, json!({}));
        poll_read(&mut app);
        assert!(!open_dialogs(&app).is_empty(), "the first paste asks its question");
        assert_eq!(app.placing.pending.len(), 1);
        answer_swatches(&mut app, true);
        placed(&mut app);
        assert!(swatches_asked(&app));
        answer_swatches(&mut app, true);
        let st = app.session.doc().unwrap();
        let xs: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
        let expected = if id.ends_with("Front") { vec![100.0, 10.0, 10.0] } else { vec![10.0, 10.0, 100.0] };
        assert_eq!(xs, expected, "{id}");
    }
}

/// The Place dialog's OK with one file, with several (the place cursor and its thumbnails), a
/// drop on the canvas and [`crate::io::place_bytes`] read their files off the UI thread;
/// `file.place` and `file.place.queue` from MCP and scripts read them at once, with the replies
/// they have always had.
#[test]
fn what_the_user_places_is_read_off_the_ui_thread_and_commands_read_at_once() {
    let mut app = app(true);
    let (a, b) = (saved("routes", "a.tif", &picture(Tiff, 60, 40)), saved("routes", "b.bmp", &picture(Bmp, 60, 40)));
    let r = app.run("file.place", json!({"path": a})).unwrap();
    assert!(r["ids"].is_array() && app.placing.pending.is_empty(), "{r}");
    let r = app.run("file.place.queue", json!({"paths": [b]})).unwrap();
    assert!(r["count"] == 1 && app.placing.pending.is_empty(), "{r}");
    assert_eq!(app.place.thumbnails(), ["b.bmp"]);
    app.select_tool("selection");
    // The Place dialog's OK with one file.
    app.run("file.place", json!({"paths": [a]})).unwrap();
    ok_place(&mut app);
    assert_eq!(app.placing.pending.len(), 1);
    placed(&mut app);
    assert_eq!(names(&app), ["a.tif", "a.tif"]);
    // With several: the place cursor is loaded once they are read.
    app.run("file.place", json!({"paths": [a, b]})).unwrap();
    ok_place(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "both files are read together");
    assert_eq!(app.ui.status, "Placing a.tif, b.bmp…");
    assert_eq!(app.session.tool_id(), "selection");
    let (inspect, _) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
    let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &crate::testing::ui_context(), &inspect) else { panic!("not done") };
    assert_eq!(r["result"]["placing"], json!(["a.tif, b.bmp"]), "ui.inspect lists the files being read");
    placed(&mut app);
    assert_eq!((app.session.tool_id(), app.session.tool_options()["count"].as_u64()), ("place", Some(2)));
    assert_eq!(app.place.thumbnails(), ["a.tif", "b.bmp"]);
    app.select_tool("selection");
    // A drop and bytes placed without a path.
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(100.0, 100.0), embed: false });
    crate::place::drop_files(&mut app, vec![(drop, ("b.bmp".into(), Some(b.clone()), vec![]))]);
    crate::io::place_bytes(&mut app, "c.png", &picture(Png, 10, 10)).unwrap();
    assert_eq!(app.placing.pending.len(), 2);
    placed(&mut app);
    assert_eq!(names(&app), ["a.tif", "a.tif", "b.bmp", "c.png"]);
}

/// The Place dialog's line about each file is read off the UI thread: the lines are empty when
/// the dialog opens, and then show what the lines read at once show.
#[test]
fn the_place_dialogs_lines_are_read_off_the_ui_thread() {
    let p = json!({"paths": [saved("lines", "a.tif", &picture(Tiff, 60, 40)), saved("lines", "notes.xyz", b"hello")]});
    let mut at_once = app(false);
    at_once.run("file.place", p.clone()).unwrap();
    let want = place_lines(&at_once);
    assert!(want[0].starts_with("60 × 40 px"), "{want:?}");
    let mut app = app(true);
    app.run("file.place", p).unwrap();
    assert_eq!(place_lines(&app), ["", ""]);
    let host = app.dialogs().expect("the window's dialog host");
    crate::place::wait_lines(&mut app);
    let reading = host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().expect("the dialog stays open");
        crate::place::fill_lines(&mut app, &d.files, &mut d.info)
    });
    assert!(!reading, "the lines were read");
    assert_eq!(place_lines(&app), want);

    // A canvas change must refresh the lines even after the first worker completed.
    app.session.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().unwrap();
        d.info.fill("stale dimensions".into());
        crate::place::fill_lines(&mut app, &d.files, &mut d.info);
    });
    crate::place::wait_lines(&mut app);
    host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().unwrap();
        assert!(!crate::place::fill_lines(&mut app, &d.files, &mut d.info));
    });
    assert_eq!(place_lines(&app), want);
}

/// Files dropped together are read one at a time, as when they are read at once, so a batch of
/// large pictures is not decoded all at once.
#[test]
fn files_dropped_together_are_read_one_at_a_time() {
    let files: Vec<String> = (0..4).map(|i| saved("one-at-a-time", &format!("large{i}.tif"), &picture(Tiff, 1500, 1500))).collect();
    let mut app = app(true);
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(200.0, 150.0), embed: false });
    let dropped = files.iter().map(|p| (drop, (vectorcraft_engine::cmd::fileio::file_name(p), Some(p.clone()), vec![]))).collect();
    crate::place::drop_files(&mut app, dropped);
    placed(&mut app);
    assert_eq!(names(&app).len(), 4);
    assert_eq!(app.placing.reading.most(), 1, "the most reads at once");
}

/// Pastes whose bitmaps are read off the UI thread paste nothing when File › Revert threw away the
/// content of their document before they were read: the clipboard and the selection stay as they
/// are, and the status bar says why. A Paste in Front given after the Revert, while a paste given
/// before it waits, does not follow that paste: it goes in front of what was selected when it was
/// given.
#[test]
fn a_paste_whose_document_was_reverted_meanwhile_pastes_nothing() {
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let (pasting, _) = pasting_app(true, bitmap, None, true);
    let (mut app, _) = saved_and_changed(pasting, "revert-paste");
    app.run("select.set", json!({"ids": []})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 2);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let (reverted, clipboard) = (state(&app), app.session.clipboard.clone());
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in was reverted");
    assert!(state(&app) == reverted, "nothing is pasted");
    assert!(app.session.clipboard == clipboard, "the clipboard is unchanged");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste waits");
    // A paste given before a Revert, and one given after it with the same (empty) selection.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    assert_eq!(app.placing.pending.len(), 2);
    let below = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [below]})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order.len(), 3, "one picture is pasted");
    assert_eq!(st.selection.objects, [order[2]], "pasted on top, with nothing selected as when it was given");
    assert!(matches!(st.doc.node(order[2]).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))));
}

/// A paste that waits for its own Swatch Conflict dialog pastes nothing once File › Revert (on its
/// own or in a batch) threw away the content of its document: confirming the dialog gives an
/// error, and the document and the clipboard stay as they are.
#[test]
fn a_deferred_swatch_paste_is_dropped_when_its_document_is_reverted() {
    for batch in [false, true] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let (mut app, _) = saved_and_changed(app, &format!("revert-swatch-{batch}"));
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        let revert = json!({"command": "file.revert", "params": {"confirmed": true}});
        if batch {
            app.run("command.batch", json!({"commands": [revert]})).unwrap();
        } else {
            app.run("file.revert", json!({"confirmed": true})).unwrap();
        }
        let reverted = state(&app);
        assert!(swatches_asked(&app), "batch {batch}");
        answer_swatches(&mut app, true);
        assert!(app.ui.status.contains("was reverted"), "{}", app.ui.status);
        assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
        assert!(app.session.clipboard == clipboard);
        assert!(state(&app) == reverted, "batch {batch}: nothing is pasted");
    }
}

/// Makes every file being read old enough for its window.
fn age(app: &mut VectorcraftApp) {
    for p in &mut app.placing.pending {
        p.started -= 2.0 * crate::export_progress::DELAY;
    }
}

/// Draws one frame of the progress window → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context) -> String {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::export_progress::show(app, ui));
    out.textures_delta.clear();
    let mut texts = String::new();
    for (t, _) in crate::tests_labels::text_shapes(&out) {
        texts.push_str(t.galley.text());
        texts.push('\n');
    }
    texts
}

/// A ready placement leaves the canvas free to finish a Dimension preview, then places the file.
#[test]
fn place_progress_waits_for_a_live_dimension_preview() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut app = app(true);
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    app.select_tool("dimension");
    let view = vectorcraft_engine::ViewInfo::default();
    let click = |app: &mut VectorcraftApp, x, y| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        }
    };
    click(&mut app, 20.0, 20.0);
    click(&mut app, 80.0, 20.0);
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 50.0, 60.0), view);
    assert!(app.session.in_interaction());

    let path = saved("dimension-progress", "Placed.png", &picture(Png, 16, 16));
    start(&mut app, &json!({"path": path, "at": [250, 180]}), false).unwrap();
    poll_read(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "the file waits for the preview");
    age(&mut app);
    progress(&mut app, &ctx); // The first frame measures the new window.
    assert_eq!(progress(&mut app, &ctx), "", "Place progress must leave the Dimension click available");
    assert!(!app.any_dialog_open());
    // Over the Home screen its window, with Cancel only, would keep the user from the document.
    crate::menus::invoke(&mut app, "app.home", json!({}));
    assert!(crate::menus::home_covers_document(&app) && app.session.in_interaction());
    progress(&mut app, &ctx);
    assert_eq!(progress(&mut app, &ctx), "", "the way back to the preview stays open");
    app.ui.home = None;

    click(&mut app, 50.0, 60.0);
    assert!(!app.session.in_interaction());
    placed(&mut app);
    assert!(names(&app).iter().any(|name| name == "Placed.png"));
    let doc = &app.session.doc().unwrap().doc;
    assert!(doc.layers.iter().flat_map(|layer| layer.children().into_iter().flatten()).any(|node| node.extras().dimension.is_some()));
}

/// #5930: placing a file that takes longer than 0.4 s shows a progress window with its name,
/// an indeterminate moving bar and a Cancel button (Escape); never two modals at once.
#[test]
fn a_file_that_takes_a_while_to_place_shows_a_progress_window() {
    // Each read waits until `go` is dropped.
    let (go, hold) = channel::<()>();
    let hold = Mutex::new(hold);
    let services = Services {
        read: Some(Box::new(move |p: &str| {
            let _ = hold.lock().map(|hold| hold.recv());
            std::fs::read(p).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::tests_background::threaded(&mut app);
    app.placing.off_the_ui_thread = true;
    // The app's clock stands still: a read is only old enough for its window after `age`.
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();

    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    assert_eq!(progress(&mut app, &ctx), "", "nothing placing");

    let slow_path = saved("progress", "slow.png", &picture(Png, 100, 100));
    let p = json!({"path": slow_path, "at": [200, 150]});
    start(&mut app, &p, false).unwrap();

    // Not shown before DELAY (0.4 s)
    assert_eq!(progress(&mut app, &ctx), "", "not at once");
    age(&mut app);
    progress(&mut app, &ctx); // measures first
    let texts = progress(&mut app, &ctx);
    for want in ["Placing slow.png…", "Reading the file…", "Cancel"] {
        assert!(texts.contains(want), "{want} in {texts}");
    }
    assert!(!texts.contains("Continue in Background"), "no background button in {texts}");
    assert!(!texts.contains("waiting"), "{texts}");

    // A read that waits for the installed fonts says so.
    app.placing.pending[0].fonts.store(true, Ordering::Release);
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Loading fonts…") && !texts.contains("Reading the file…"), "{texts}");

    // Another file queued shows more waiting
    let next_path = saved("progress", "next.png", &picture(Png, 100, 100));
    start(&mut app, &json!({"path": next_path, "at": [200, 150]}), false).unwrap();
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Placing slow.png…") && texts.contains("waiting"), "{texts}");
    assert!(app.any_dialog_open());

    // Releasing the read applies both files without dismissing the progress window first.
    drop(go);
    placed(&mut app);
    assert_eq!(progress(&mut app, &ctx), "", "completion closes progress");
}

/// #5930: cancelling a place aborts the operation, drops the parsed asset, leaves the document
/// completely unmodified (no undo step added, no nodes added), and clears the status bar.
#[test]
fn cancelling_a_place_places_nothing() {
    // Each read waits until `go` is dropped.
    let (go, hold) = channel::<()>();
    let hold = Mutex::new(hold);
    let services = Services {
        read: Some(Box::new(move |p: &str| {
            let _ = hold.lock().map(|hold| hold.recv());
            std::fs::read(p).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::tests_background::threaded(&mut app);
    app.placing.off_the_ui_thread = true;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();

    let before = state(&app);
    let initial_names = names(&app);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));

    let slow_path = saved("cancel", "slow.png", &picture(Png, 100, 100));
    let p = json!({"path": slow_path, "at": [200, 150]});
    start(&mut app, &p, false).unwrap();

    assert!(crate::menus::enabled(&app, "file.cancelPlace"));
    assert!(crate::opening::long_operation_busy(&app));
    assert!(app.ui.status.starts_with("Placing"));

    // Cancel the place operation
    let cancelled = app.run("file.cancelPlace", json!({})).unwrap();
    assert_eq!(cancelled["cancelled"], 1);
    assert!(app.placing.pending.is_empty());
    assert!(!crate::opening::long_operation_busy(&app));
    assert!(!app.ui.status.starts_with("Placing"), "{}", app.ui.status);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));

    // Let the background read finish and drain
    drop(go);
    read_finished(&app);
    poll(&mut app);

    // Document must be completely unmodified
    assert_eq!(state(&app), before, "document unmodified, no undo step added");
    assert_eq!(names(&app), initial_names, "no document nodes mutated or added");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), 0, "no undo step added");
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// The busy indicator shows the waiting message for a decoded paste, independently of ui.status.
/// A read still in flight, a failed read and a disconnected reader keep the reading label.
#[test]
fn the_status_bar_distinguishes_a_waiting_paste_from_a_read() {
    for fails in [false, true] {
        let mut app = paste_during_a_press();
        wait(&mut app);
        let p = app.placing.pending.first_mut().unwrap();
        let result = p.done.recv().unwrap();
        let (tx, done) = channel();
        p.done = done;
        poll(&mut app);
        assert!(status_text(&mut app).contains("Pasting…"), "a read still in flight");
        if fails {
            tx.send(Err("read failed".into())).unwrap();
        } else {
            tx.send(result).unwrap();
        }
        poll(&mut app);
        app.status("Another message");
        let shown = status_text(&mut app);
        assert_eq!(shown.contains(WAITING), !fails, "{shown}");
        assert_eq!(shown.contains("Pasting…"), fails, "{shown}");
        // Once consumed, another poll must keep the cached result rather than treating the reader
        // as disconnected. Cancel also clears the busy indicator without replacing a newer message.
        drop(tx);
        poll(&mut app);
        assert_eq!(status_text(&mut app), shown);
        cancel_all(&mut app);
        assert!(status_text(&mut app).contains("Another message"));
    }

    let mut app = paste_during_a_press();
    wait(&mut app);
    let (tx, done) = channel();
    app.placing.pending[0].done = done;
    drop(tx);
    poll(&mut app);
    assert!(status_text(&mut app).contains("Pasting…"), "a disconnected reader does not promise a paste");
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Up, 380.0, 270.0), view);
    let before = state(&app);
    poll(&mut app);
    assert!(app.placing.pending.is_empty());
    assert!(status_text(&mut app).contains("the file stopped being read"));
    let after = state(&app);
    assert!(after.0 == before.0 && after.2 == before.2, "a disconnected reader pastes nothing and records no undo step");
}

/// A decoded paste behind a question uses the waiting busy label until the question closes.
#[test]
fn the_status_bar_shows_a_paste_waiting_for_a_dialog() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    let question = crate::tests::picks::show_question(&mut app);
    poll_read(&mut app);
    assert!(status_text(&mut app).contains(WAITING));
    assert_eq!(app.placing.pending.len(), 1);
    crate::tests::picks::close_shown(&mut app, question);
    poll(&mut app);
    assert!(app.placing.pending.is_empty());
    assert!(!status_text(&mut app).contains(WAITING));
    let pasted = app.session.doc().unwrap().selection.objects.first().and_then(|id| app.session.doc().unwrap().doc.node(*id));
    assert!(matches!(pasted.map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))));
}

/// A paste whose bitmap is ready while a press is held waits and says so in the status bar. When the canvas gave the
/// tool that press and its release never came (the framework holds no gesture and no button is down), the next canvas
/// frame drops the press, and the paste goes in.
#[test]
fn a_paste_waiting_on_a_press_whose_release_was_lost_is_pasted() {
    let mut app = paste_during_a_press();
    // The press came from the canvas, which keeps where it landed until its release or cancel.
    app.canvas.grab = Some(craft_geom::Point::new(350.0, 250.0));
    let undo = app.session.doc().unwrap().history.undo.len();
    poll_read(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "the paste waits for the press");
    assert_eq!(app.ui.status, WAITING);
    assert!(status_text(&mut app).contains(WAITING));
    canvas_frame(&mut app, vec![]);
    assert!(app.canvas.grab.is_none() && !app.session.pointer_held() && !app.session.tool_busy(), "the lost press is dropped");
    poll(&mut app);
    assert!(app.placing.pending.is_empty(), "the paste goes in");
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step, the paste's");
    assert_eq!(st.selection.objects.len(), 1, "the picture is selected");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
}

/// The Home screen shown during a press the canvas gave the tool draws no canvas for its release to reach: the press is
/// dropped there once no button is down, so nothing waits for it.
#[test]
fn the_home_screen_drops_a_press_whose_release_was_lost() {
    let mut app = paste_during_a_press();
    app.canvas.grab = Some(craft_geom::Point::new(350.0, 250.0));
    app.ui.home = Some(crate::menus::home_key(&app));
    canvas_frame(&mut app, vec![]);
    assert!(crate::menus::home_showing(&app), "the Home screen shows");
    assert!(app.canvas.grab.is_none() && !app.session.pointer_held() && !app.session.tool_busy(), "the lost press is dropped");
    assert!(!crate::canvas::edit_in_progress(&app), "nothing waits for it");
}

/// A paste still waits for a drag the user holds on the canvas, frame after frame, and goes in once it is released.
#[test]
fn a_paste_waits_for_a_drag_held_on_the_canvas() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    canvas_frame(&mut app, vec![]);
    app.select_tool("selection");
    let view = app.canvas_view().unwrap();
    let (from, to) = (view.to_screen(craft_geom::Point::new(350.0, 250.0)), view.to_screen(craft_geom::Point::new(380.0, 270.0)));
    canvas_frame(&mut app, vec![egui::Event::PointerMoved(from), primary(from, true)]);
    canvas_frame(&mut app, vec![egui::Event::PointerMoved(to)]);
    assert!(app.canvas.grab.is_some() && app.session.tool_busy() && app.session.pointer_held());
    let undo = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    poll_read(&mut app);
    for _ in 0..3 {
        canvas_frame(&mut app, vec![]);
        poll(&mut app);
        assert_eq!(app.placing.pending.len(), 1, "the paste waits while the drag is held");
        assert!(app.session.pointer_held(), "the held press stays the tool's");
    }
    assert_eq!(app.ui.status, WAITING);
    canvas_frame(&mut app, vec![primary(to, false)]);
    poll(&mut app);
    assert!(app.placing.pending.is_empty(), "the paste goes in after the release");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step, the paste's");
    let pasted = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind);
    assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Image(_))), "the picture is pasted and selected: {pasted:?}");
}

/// Cancel Place drops a paste that waits for a press: nothing is pasted, the status bar clears and no undo step is
/// recorded, also once the press ends.
#[test]
fn canceling_drops_a_waiting_paste() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = paste_during_a_press();
    let before = state(&app);
    poll_read(&mut app);
    assert_eq!(app.ui.status, WAITING);
    assert!(crate::menus::enabled(&app, "file.cancelPlace"));
    let cancelled = app.run("file.cancelPlace", json!({})).unwrap();
    assert_eq!(cancelled["cancelled"], 1);
    assert!(app.placing.pending.is_empty());
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 380.0, 270.0), view);
    poll(&mut app);
    let after = state(&app);
    assert!(after.0 == before.0, "nothing is pasted");
    assert_eq!(after.2, before.2, "no undo step");
}

/// Canceling an unfinished or disconnected read never waits for it and does not apply its paste.
#[test]
fn canceling_a_paste_without_a_result_leaves_the_document_unchanged() {
    for disconnected in [false, true] {
        let mut app = paste_during_a_press();
        wait(&mut app);
        let (tx, done) = channel();
        app.placing.pending[0].done = done;
        let tx = if disconnected {
            drop(tx);
            None
        } else {
            Some(tx)
        };
        let before = state(&app);
        assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
        assert!(app.placing.pending.is_empty() && app.placing.chains.is_empty());
        if let Some(tx) = tx {
            tx.send(Err("read failed after cancellation".into())).unwrap();
        }
        poll(&mut app);
        assert!(app.placing.canceled_pastes.is_empty(), "the completed or disconnected observation is released");
        assert!(state(&app) == before, "disconnected={disconnected}: no paste or undo step");
    }
}

/// A paste canceled behind one that waits on its Swatch Conflict question leaves their chain, and the question's
/// answer still pastes the first one: then no paste of the chain waits.
#[test]
fn canceling_a_paste_behind_a_swatch_question_leaves_its_chain() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.placing.for_user = true;
    let queued = app.run("edit.pasteInPlace", json!({}));
    app.placing.for_user = false;
    assert_eq!(queued.unwrap()["background"], true);
    assert_eq!(app.placing.chains.len(), 1, "the second paste joins the first one's chain");
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    let undo = app.session.doc().unwrap().history.undo.len();
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "the answered paste goes in, as one undo step");
    assert_eq!(st.doc.layers[0].children().unwrap().len(), 1, "one copy is pasted");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste of the chain waits");
}

/// A paste that was queued before its document's type was being edited pastes its characters into that type once Swatch
/// Conflict is answered, over the selection the question was asked for.
#[test]
fn a_queued_paste_of_characters_goes_into_the_type_being_edited() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let brand = |app: &mut VectorcraftApp, color: &str| {
        app.run("swatch.new", json!({"name": "Brand", "color": color, "global": true})).unwrap();
    };
    let type_of = |app: &mut VectorcraftApp, text: &str| app.run("text.create", json!({"x": 20, "y": 200, "text": text})).unwrap()["id"].clone();
    let edit = |app: &mut VectorcraftApp, id: &Value, start: usize, end: usize| {
        let view = app.view_info();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    brand(&mut app, "#ff0000");
    let source = type_of(&mut app, "Hi");
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    edit(&mut app, &source, 0, 2);
    app.run("edit.copy", json!({})).unwrap();
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    brand(&mut app, "#0000ff");
    let into = type_of(&mut app, "abcd");
    let view = app.view_info();
    app.session.select_tool("selection", view).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1, "the paste is queued");
    // The Type tool takes what was copied last, without a clipboard of the system's to read.
    no_system_clipboard(&mut app);
    edit(&mut app, &into, 1, 3);
    placed(&mut app);
    assert!(swatches_asked(&app) && app.placing.swatch_paste.is_some());
    // What another app copies meanwhile is not what this paste asked about.
    let text = Some(Flavour { mime: TEXT, data: b"xyz".to_vec() });
    app.clipboard = Clipboard::new(OtherApps { bitmap: None, text, converts: true, fails: false, thread: Arc::default(), holds: vec![] });
    answer_swatches(&mut app, true);
    let node = app.session.doc().unwrap().doc.node(NodeId(into.as_u64().unwrap())).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!("not type") };
    assert_eq!(t.plain_text(), "aHid", "{}", app.ui.status);
    assert!(app.session.doc().unwrap().doc.swatch("Brand 2").is_some(), "Add brings the copied color");
    assert!(app.placing.chains.is_empty() && app.placing.swatch_paste.is_none(), "no paste waits");
}

/// The selection a failed Replace gives back, after the object it swaps was selected in its place.
fn swapped_out(app: &mut VectorcraftApp, other: NodeId) -> Reselect {
    let user = app.session.doc().unwrap().selection.clone();
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let st = app.session.doc().unwrap();
    Reselect { doc: st.uid, swapped: st.selection.clone(), selections: st.selections, art: st.doc.clone(), isolation: st.isolation, user }
}

/// Restore `back`, then check that the journal entries the restore added select the same again
/// when they are run after the swapped object is selected.
fn reselect_and_replay(app: &mut VectorcraftApp, back: &Reselect, other: NodeId) {
    let from = app.session.journal.len();
    reselect(app, back);
    let restored = app.session.doc().unwrap().selection.clone();
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    assert!(!steps.is_empty(), "the journal records the restored selection");
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.doc().unwrap().selection, restored, "the journal replays the restored selection");
}

#[test]
fn a_restored_segment_selection_replays_as_segments() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.segments", json!({"id": mine.0, "segments": [[0, 1], [0, 3]]})).unwrap();
    assert!(!app.session.doc().unwrap().selection.segments.is_empty());
    let back = swapped_out(&mut app, other);
    reselect_and_replay(&mut app, &back, other);
    let segments = &app.session.doc().unwrap().selection.segments[&mine];
    assert_eq!(segments.iter().copied().collect::<Vec<_>>(), [(0, 1), (0, 3)]);
}

#[test]
fn a_restore_inside_a_canceled_undo_group_leaves_the_journal() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let before = app.session.journal.len();
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    let made = NodeId(app.run("shape.rectangle", json!({"x": 120, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [made.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![made]);
    let last = app.session.journal.last().cloned().unwrap();
    assert_eq!(last, ("select.set".to_string(), json!({"ids": [made.0]})), "the restore is journaled");
    app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
    let left: Vec<&str> = app.session.journal.since(before).iter().map(|(id, _)| id.as_str()).collect();
    assert!(!left.iter().any(|id| *id == "select.set" || *id == "shape.rectangle"), "{left:?}");
}

#[test]
fn a_restored_selection_is_journaled_and_brings_its_paints_back() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    // Selecting the red rectangle loads its paints for new art.
    app.run("select.none", json!({})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let red = app.session.paint.clone();
    let back = swapped_out(&mut app, other);
    assert_ne!(app.session.paint, red, "selecting the swapped object loads its paints");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine]);
    assert_eq!(app.session.paint, red, "the restored selection's paints are the paints for new art");
    let last = app.session.journal.last().cloned().unwrap();
    assert_eq!(last, ("select.set".to_string(), json!({"ids": [mine.0]})), "the journal records the restored selection");
    // Replayed, the journal leaves the same paints for new art.
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    app.run(&last.0, last.1).unwrap();
    assert_eq!(app.session.paint, red, "the replay loads the same paints");
}

#[test]
fn a_restored_selection_gives_new_art_its_appearance_with_basic_appearance_off() {
    let mut app = app(false);
    app.session.prefs.new_art_basic = false;
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let red = app.session.paint.clone();
    let back = swapped_out(&mut app, other);
    assert_ne!(app.session.paint, red, "new art takes the swapped object's appearance");
    reselect(&mut app, &back);
    assert_eq!(app.session.paint, red, "new art takes the restored object's appearance again");
}

#[test]
fn a_restore_after_a_defaults_only_paint_gives_new_art_the_restored_appearance() {
    let mut app = app(false);
    app.session.prefs.new_art_basic = false;
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    app.run("select.set", json!({"ids": [mine.0, other.0]})).unwrap();
    let back = swapped_out(&mut app, mine);
    let red = app.session.paint.clone();
    app.run("paint.setFill", json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    assert_ne!(app.session.paint, red, "the defaults-only paint changes the defaults");
    let from = app.session.journal.len();
    reselect(&mut app, &back);
    assert_eq!(app.session.paint, red, "new art takes the restored selection's appearance");
    // Replayed after the same defaults-only paint, the journal leaves the same defaults.
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.paint, red, "the replay gives new art the same appearance");
}

#[test]
fn a_restored_symbol_part_leaves_the_paints_as_its_replay_does() {
    let mut app = app(false);
    let rect = |app: &mut VectorcraftApp, x: i32, color: &str| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        id
    };
    let (left, right) = (rect(&mut app, 10, "#ff0000"), rect(&mut app, 40, "#00ff00"));
    let other = NodeId(rect(&mut app, 120, "#0000ff"));
    let instance = app.run("symbol.new", json!({"type": "dynamic", "ids": [left, right]})).unwrap()["id"].as_u64().unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let back = swapped_out(&mut app, other);
    let blue = app.session.paint.clone();
    let from = app.session.journal.len();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.symbol_part.as_ref().map(|p| p.path.clone()), Some(vec![0]));
    // `symbol.instance.selectPart` keeps the paints for new art, and so does the restore.
    assert_eq!(app.session.paint, blue, "the restored part keeps the paints for new art");
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    assert!(steps.iter().any(|(id, _)| id == "symbol.instance.selectPart"), "{steps:?}");
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.paint, blue, "the replay leaves the same paints");
}

/// The objects selected before the swap, with two rectangles drawn: the user's and the swapped one.
fn two_rectangles(app: &mut VectorcraftApp) -> (NodeId, NodeId) {
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (mine, other) = (rect(10.0), rect(60.0));
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    (mine, other)
}

#[test]
fn a_raised_revision_alone_does_not_block_the_restore() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    // The rollback of a failed Replace puts the document back as it was and raises its revision
    // (`Session::place_read`), which this does alone.
    let uid = app.session.doc().unwrap().uid;
    app.session.document_mut(uid).unwrap().revision += 1;
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

#[test]
fn a_selection_undo_and_redo_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "Redo selects the object again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the selection Redo gave back is kept");
}

#[test]
fn a_selection_isolation_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("object.exitIsolation", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection leaving isolation made is kept");
}

#[test]
fn a_selection_a_batch_step_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    let steps = json!([{"command": "object.isolate", "params": {"id": group.0}}, {"command": "object.exitIsolation"}]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection the batch made is kept");
}

#[test]
fn leaving_isolation_onto_the_swapped_group_keeps_it_selected() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    app.run("object.exitIsolation", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection leaving isolation made is kept");
}

#[test]
fn a_selection_a_lock_and_unlock_batch_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    let steps = json!([{"command": "object.lock"}, {"command": "object.unlockAll"}]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "Unlock All selects what it unlocks");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the selection the batch made is kept");
}

#[test]
fn a_selection_is_not_restored_into_another_isolation() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": []})).unwrap();
    let mut back = swapped_out(&mut app, group);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections) = (st.selection.clone(), st.selections);
    let selected = st.selection.objects.clone();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, selected, "the selection made in isolation is kept");
}

#[test]
fn a_command_that_fails_and_puts_the_selection_back_does_not_block_the_restore() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    let far = NodeId(app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let mut back = back;
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections, back.art) = (st.selection.clone(), st.selections, st.doc.clone());
    assert!(app.run("object.pathfinder.intersect", json!({"ids": [other.0, far.0]})).is_err(), "disjoint shapes have no intersection");
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the failed command puts the selection back");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

#[test]
fn a_symbol_part_is_not_restored_after_an_edit() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let mut back = swapped_out(&mut app, other);
    back.user.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: mine, path: vec![0] });
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "a part of art that may have changed is not restored");
}

#[test]
fn selected_anchors_of_a_reversed_path_are_not_restored() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.anchors", json!({"id": mine.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let back = swapped_out(&mut app, other);
    app.run("path.reverse", json!({"ids": [mine.0], "reversed": true})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the edit keeps the selection");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "anchor numbers of the edited path are not restored");
}

#[test]
fn an_edit_that_keeps_the_selection_still_restores_it() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    let revision = app.session.doc().unwrap().revision;
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    assert_ne!(app.session.doc().unwrap().revision, revision, "the edit changes the document");
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the edit keeps the selection");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

/// Selected type that was laid out again in new fonts is as the user left it. Anchors selected in an object that changed with
/// it are not restored.
#[test]
fn type_laid_out_again_is_selected_again() {
    for anchors in [false, true] {
        let mut app = app(false);
        let (mine, other) = two_rectangles(&mut app);
        let text = crate::testing::add_stand_in_type(&mut app, 20.0, 200.0);
        app.run("select.set", json!({"ids": [mine.0, text.0]})).unwrap();
        let mut back = swapped_out(&mut app, other);
        if anchors {
            back.user.anchors.insert(text, [(0, 0)].into());
        }
        crate::testing::lay_type_out_again(&mut app);
        reselect(&mut app, &back);
        let expected = if anchors { vec![other] } else { vec![mine, text] };
        assert_eq!(app.session.doc().unwrap().selection.objects, expected, "anchors selected: {anchors}");
    }
}

#[test]
fn a_restored_selection_leaves_out_guides_locked_since() {
    let mut app = app(false);
    let other = NodeId(app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.guides.len(), 1, "the ruler guide is selected");
    let mut back = swapped_out(&mut app, other);
    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections) = (st.selection.clone(), st.selections);
    reselect(&mut app, &back);
    assert!(app.session.doc().unwrap().selection.guides.is_empty(), "the locked guide is not selected again");
}

#[test]
fn a_restored_selection_keeps_new_art_on_a_locked_artboard() {
    let mut app = app(false);
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (other, drawn) = (rect(60.0), rect(10.0));
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![drawn], "new art is selected");
    let back = swapped_out(&mut app, other);
    reselect(&mut app, &back);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects, vec![drawn], "the new art is selected again");
    assert!(st.selection.new_art.contains(&drawn), "it is still new art");
}

/// The Place dialog's OK with several files says in the status bar which thumbnails lack an image,
/// and keeps every note for its hover. With the memory for the image's inks it says nothing.
#[test]
fn a_place_cursor_whose_thumbnails_lack_an_image_says_so() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [184, 0, 95, 29].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im)))).unwrap();
    let card = vectorcraft_format::save_file(&d);
    let files = [json!({"path": saved("lacking", "a.vectorcraft", &card)}), json!({"path": saved("lacking", "b.vectorcraft", &card)})];
    let mut app = app(false);
    let load = |app: &mut VectorcraftApp| crate::place::confirm(app, files.to_vec(), Default::default()).unwrap();
    let r = with_image_room(1, || load(&mut app));
    let notes: Vec<String> =
        r["files"].as_array().unwrap().iter().map(|f| format!("{}: {}", f["name"].as_str().unwrap(), warnings(f).concat())).collect();
    assert_eq!(notes.len(), 2, "{r}");
    assert!(notes[0].starts_with("a.vectorcraft: an image"), "{notes:?}");
    assert_eq!(app.ui.status, format!("Loaded the place cursor with 2 notes on its thumbnails: {}", notes[0]));
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
    app.status("");
    load(&mut app);
    assert_eq!(app.ui.status, "", "the thumbnails show the image");
}
