//! Windows metafiles another app copied paste as vector art (M4.95, through the system clipboard
//! service of M4.57), and so do copied EPS, `.ai` and CAD drawing files.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{ClipboardError, Flavor};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{
    AI, AICB, DWG, DXF, EMF, EPS, FREEHAND, FREEHAND_8, FREEHAND_9, Flavour, HPGL, OBJECTS, PASTE_ORDER, PDF, PNG, PRIVATE, SVG, TEXT, file_flavour,
};
use vectorcraft_testkit::ai;

use crate::VectorcraftApp;
use crate::sysclip::{ClipboardReadError, FORMATS_ONLY, PICTURE_INSTEAD, engine_flavour, import_command, imports_as_image, registered_format};
use crate::tests_sysclip::{app, blue_png, copy_after_read_of, copy_elsewhere, copy_rect, count, defer_reads, host_paste, pasted, run};

/// Formats another app copied, by type.
type Offer = Vec<(&'static str, Vec<u8>)>;

/// An EPS whose program the reader doesn't know, with an EPSI preview of 4 by 2 pixels.
const PREVIEW_EPS: &[u8] = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
    %%BeginPreview: 4 2 1 2\n% C0\n% C0\n%%EndPreview\nfrobnicate\n";

/// The same EPS without its preview.
const UNREADABLE_EPS: &[u8] = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\nfrobnicate\n";

/// An 80 pt triangle as a legacy `.ai` program that names its operators' prolog.
const LEGACY_PATHS: &[u8] = b"%!PS-Adobe-3.0\n%%Creator: a drawing app\n%%BoundingBox: 0 0 200 100\n\
    %AI3_TemplateBox: 288 384 288 384\n%%EndComments\n%%BeginProlog\n%%IncludeResource: procset Legacy_Paths 1.0 0\n%%EndProlog\n\
    %%BeginSetup\nLegacy_Paths /initialize get exec\n%%EndSetup\n\
    0 0 0 1 K\n1 w\n10 10 m\n90 10 L\n90 90 L\n10 10 L\nS\n%%Trailer\nLegacy_Paths /terminate get exec\n%%EOF\n";

/// An EMF of a 30 pt circle.
fn circle_emf() -> Vec<u8> {
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    other.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let emf = other.execute("document.export", &json!({"format": "emf"})).unwrap();
    vectorcraft_format::base64_decode(emf["dataBase64"].as_str().unwrap()).unwrap()
}

/// How a test pastes: each way reads the system clipboard with its own code.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// `edit.paste` over the control protocol, read at once.
    Command,
    /// The user's Paste where the platform clipboard is read on the UI thread and pictures later.
    Pictures,
    /// The user's Paste read whole on the paste worker, as on Windows.
    Worker,
}

const WAYS: [Way; 3] = [Way::Command, Way::Pictures, Way::Worker];

/// What a paste of `offer` in `way` leaves: the app, the paste's error or status text, and on the
/// worker the types each read asked for.
struct Pasting {
    app: VectorcraftApp,
    said: String,
    reads: Vec<Vec<String>>,
}

/// Pastes `offer` in `way`, with a rectangle copied in the app before.
fn paste(offer: Offer, way: Way) -> Pasting {
    let (mut app, board) = app();
    copy_rect(&mut app);
    copy_elsewhere(&board, offer.clone());
    let reads = Arc::new(Mutex::new(vec![]));
    if way == Way::Worker {
        let reads = reads.clone();
        app.services.clipboard_read_later = Some(Box::new(move |_| {
            let (offer, reads) = (offer.clone(), reads.clone());
            Some(Box::new(move |mimes: &[&str]| {
                reads.lock().unwrap().push(mimes.iter().map(|m| (*m).to_string()).collect());
                let bitmap = |m: &str, f: &str| m == vectorcraft_engine::cmd::clipboard::BITMAP && f == PNG;
                let found = mimes.iter().find_map(|m| offer.iter().find(|(f, _)| f == m || bitmap(m, f)));
                Ok(found.map(|(mime, data)| Flavor::new(*mime, data.clone())))
            }))
        }));
    }
    let said = paste_says(&mut app, way);
    let reads = reads.lock().unwrap().clone();
    Pasting { app, said, reads }
}

/// Pastes in `way` what the clipboard holds: the paste's error or status text.
fn paste_says(app: &mut VectorcraftApp, way: Way) -> String {
    app.ui.status.clear();
    let error = if way == Way::Command {
        app.run("edit.paste", json!({})).err()
    } else {
        user_pastes(app);
        None
    };
    error.unwrap_or_else(|| app.ui.status.clone())
}

/// The user's Paste, waited for when it reads on the paste worker.
fn user_pastes(app: &mut VectorcraftApp) {
    crate::tests_background::threaded(app);
    app.placing.off_the_ui_thread = true;
    crate::menus::invoke(app, "edit.paste", json!({}));
    while !app.placing.pending.is_empty() {
        let waiting = app.placing.pending.len();
        crate::placing::wait(app);
        crate::placing::poll(app);
        assert!(app.placing.pending.len() < waiting, "the paste that was read is done");
    }
}

impl Pasting {
    /// How many paths and images were pasted.
    fn paths_and_images(&self) -> (usize, usize) {
        let (mut paths, mut images) = (0, 0);
        for n in pasted(&self.app) {
            n.walk(&mut |n| match &n.kind {
                NodeKind::Path { .. } => paths += 1,
                NodeKind::Image(_) => images += 1,
                _ => {}
            });
        }
        (paths, images)
    }

    /// The width of what was pasted.
    fn width(&self) -> f64 {
        pasted(&self.app).iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap().width()
    }
}

/// An EPS that gives only its preview picture gives way to the metafile beside it, however the
/// paste reads the clipboard.
#[test]
fn an_eps_preview_gives_way_to_a_metafile() {
    let offer = vec![(EMF, circle_emf()), (PNG, blue_png()), (EPS, PREVIEW_EPS.to_vec())];
    for way in WAYS {
        let p = paste(offer.clone(), way);
        let (paths, images) = p.paths_and_images();
        assert!(paths > 0 && images == 0, "{way:?}: {paths} paths, {images} images");
        assert!((p.width() - 30.0).abs() < 0.05, "{way:?}: {}", p.width());
        assert!(!p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
    }
}

/// Beside a Craft copy that doesn't decode, art that can't be read still gives way to the formats
/// after it, however the paste reads the clipboard.
#[test]
fn art_beside_a_copy_that_cannot_be_decoded_gives_way_to_the_next_format() {
    let damaged = || (FREEHAND_9, b"damaged".to_vec());
    for way in WAYS {
        let beside = |others: Offer| paste(std::iter::once((OBJECTS, b"not a bundle".to_vec())).chain(others).collect(), way);
        let p = beside(vec![damaged(), (EPS, SQUARE_EPS.as_bytes().to_vec()), (PNG, blue_png())]);
        assert_eq!(p.paths_and_images(), (1, 0), "{way:?}: the EPS: {}", p.said);
        assert!((p.width() - 30.0).abs() < 0.05, "{way:?}: the EPS: {}", p.width());
        let p = beside(vec![(EPS, PREVIEW_EPS.to_vec()), (EMF, circle_emf())]);
        let (paths, images) = p.paths_and_images();
        assert!(paths > 0 && images == 0, "{way:?}: the metafile: {paths} paths, {images} images: {}", p.said);
        let p = beside(vec![damaged(), (PNG, blue_png())]);
        assert_eq!(p.paths_and_images(), (0, 1), "{way:?}: the bitmap: {}", p.said);
        assert!(p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
    }
}

/// With no vector format that reads, the EPS's preview pastes and the status bar says it is a
/// picture; an unreadable format beside it changes nothing.
#[test]
fn an_eps_preview_pastes_last_and_says_so() {
    let alone = vec![(EPS, PREVIEW_EPS.to_vec())];
    let damaged = vec![(FREEHAND_9, b"damaged".to_vec()), (EPS, PREVIEW_EPS.to_vec()), (EMF, b"damaged".to_vec()), (PNG, blue_png())];
    for offer in [alone, damaged] {
        for way in WAYS {
            let p = paste(offer.clone(), way);
            assert_eq!(p.paths_and_images(), (0, 1), "{way:?}");
            assert!(p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
            assert_eq!(count(&p.app), 2, "{way:?}: the rectangle and the picture");
        }
    }
}

/// An `.eps` the host read from the paste, with nothing beside it, says the same.
#[test]
fn a_copied_eps_file_that_gives_its_preview_says_so() {
    let (mut app, _) = app();
    host_paste(&mut app, &crate::testing::ui_context(), Flavour { mime: EPS, data: PREVIEW_EPS.to_vec() }, egui::Modifiers::COMMAND);
    assert!(app.ui.status.starts_with(PICTURE_INSTEAD), "{}", app.ui.status);
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_) | NodeKind::Group { .. }));
    // An `.eps` that reads says nothing.
    let (mut app, _) = crate::tests_sysclip::app();
    host_paste(&mut app, &crate::testing::ui_context(), Flavour { mime: EPS, data: SQUARE_EPS.as_bytes().to_vec() }, egui::Modifiers::COMMAND);
    assert!(!app.ui.status.starts_with(PICTURE_INSTEAD), "{}", app.ui.status);
}

/// FreeHand's own data comes first, then its legacy paths, then its EPS.
#[test]
fn freehand_clipboard_data_pastes_in_its_own_order() {
    let data = vectorcraft_freehand::synth::demo();
    let drawing = paste(vec![(FREEHAND_9, data.clone())], Way::Command).width();
    assert!((drawing - 75.0).abs() < 0.5, "another width than the other formats' art: {drawing}");
    let others = [(EMF, circle_emf()), (PNG, blue_png()), (EPS, SQUARE_EPS.as_bytes().to_vec()), (AICB, LEGACY_PATHS.to_vec())];
    for way in WAYS {
        let with = |first: Offer| paste(first.into_iter().chain(others.clone()).collect(), way);
        let p = with(vec![(FREEHAND_9, data.clone()), (FREEHAND_8, b"damaged".to_vec())]);
        assert!(p.paths_and_images().0 > 0 && (p.width() - drawing).abs() < 0.05, "{way:?}: {}", p.width());
        // An older version's data stands in for data that can't be read.
        let p = with(vec![(FREEHAND_9, b"damaged".to_vec()), (FREEHAND_8, data.clone())]);
        assert!((p.width() - drawing).abs() < 0.05, "{way:?}: {}", p.width());
        let p = with(vec![(FREEHAND_9, b"damaged".to_vec())]);
        assert!((p.width() - 80.0).abs() < 0.05, "{way:?}: the legacy paths: {}", p.width());
        // Without FreeHand's data the EPS stays ahead of the paths.
        let p = with(vec![]);
        assert!((p.width() - 30.0).abs() < 0.05, "{way:?}: the EPS: {}", p.width());
    }
}

/// What the read of the art left out shows in the status bar, all of it in the message's hover.
#[test]
fn a_paste_of_art_shows_what_was_left_out() {
    for way in WAYS {
        let p = paste(vec![(FREEHAND_9, vectorcraft_freehand::synth::text_on_path("words", 9))], way);
        assert!(p.said.starts_with("Pasted with "), "{way:?}: {}", p.said);
        let (_, notes) = p.app.ui.status_notes.as_ref().expect("the notes are kept");
        assert!(notes.iter().any(|n| n.contains("text on a path")), "{way:?}: {notes:?}");
    }
}

/// An older version's picture gives way to a PDF beside it when the newer data can't be read, as
/// any format ahead of text does.
#[test]
fn a_kept_picture_gives_way_to_every_vector_format() {
    let mut search = crate::sysclip::ArtSearch::new(&[EPS, PDF, SVG, EMF, TEXT]);
    let mut asked = vec![];
    let found = search.find(Some(Flavor::new(EPS, PREVIEW_EPS.to_vec())), &mut |mimes: &[&str]| {
        asked = mimes.iter().map(|m| (*m).to_string()).collect::<Vec<_>>();
        Ok(Some(Flavor::new(PDF, b"%PDF-1.7".to_vec())))
    });
    assert!(matches!(found, Ok(crate::sysclip::Found::Flavour(f)) if f.mime == PDF));
    assert_eq!(asked, [FORMATS_ONLY, PDF, SVG, EMF]);
}

/// A bitmap or text that is all that is left after data that can't be read pastes, and the status
/// bar says so for the bitmap.
#[test]
fn a_bitmap_after_unreadable_art_says_so() {
    for way in WAYS {
        let p = paste(vec![(FREEHAND_9, b"damaged".to_vec()), (PNG, blue_png())], way);
        assert_eq!(p.paths_and_images(), (0, 1), "{way:?}");
        assert!(p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
        // The bitmap alone is what was copied: nothing to say.
        let p = paste(vec![(PNG, blue_png())], way);
        assert_eq!((p.paths_and_images(), p.said.starts_with(PICTURE_INSTEAD)), ((0, 1), false), "{way:?}: {}", p.said);
        let p = paste(vec![(FREEHAND_9, b"damaged".to_vec()), (TEXT, b"words".to_vec())], way);
        assert!(matches!(pasted(&p.app)[0].kind, NodeKind::Text(_)), "{way:?}");
        assert!(!p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
    }
}

/// Art that can't be read, with nothing beside it, is an error: what was copied in the app before
/// is not pasted for it. An EPS without a preview keeps its reader's reason.
#[test]
fn unreadable_art_alone_pastes_nothing() {
    let eps = ("frobnicate", vec![(EPS, UNREADABLE_EPS.to_vec()), (PNG, blue_png())]);
    let freehand = ("could not be read", vec![(FREEHAND_9, b"damaged".to_vec())]);
    let paths = ("could not be read", vec![(AICB, b"damaged".to_vec())]);
    for (why, offer) in [eps, freehand, paths] {
        for way in WAYS {
            let p = paste(offer.clone(), way);
            assert_eq!(count(&p.app), 1, "{way:?}: only the copied rectangle");
            assert!(p.said.starts_with("Couldn't paste from the clipboard: ") && p.said.contains(why), "{way:?}: {}", p.said);
        }
    }
}

/// The paste worker asks once for all the formats when the first one reads, and only for better
/// vector art after an EPS that doesn't.
#[test]
fn the_worker_asks_again_only_after_art_that_cannot_be_read() {
    let p = paste(vec![(EPS, SQUARE_EPS.as_bytes().to_vec()), (EMF, circle_emf())], Way::Worker);
    assert_eq!(p.reads.len(), 1, "{:?}", p.reads);
    let p = paste(vec![(EPS, PREVIEW_EPS.to_vec()), (EMF, circle_emf()), (TEXT, b"words".to_vec())], Way::Worker);
    assert_eq!(p.reads.len(), 2, "{:?}", p.reads);
    // The clipboard's own formats: the next copied file is another picture.
    assert_eq!(p.reads[1], [FORMATS_ONLY, EMF, AICB]);
}

/// After data that can't be read, a metafile that holds only a picture pastes ahead of the text and
/// the bitmap beside it, and the status bar says it is a picture.
#[test]
fn a_picture_metafile_after_unreadable_art_pastes_ahead_of_text() {
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let png = vectorcraft_format::base64_encode(&blue_png());
    other.execute("clipboard.importImage", &json!({"dataBase64": png})).unwrap();
    other.execute("edit.paste", &json!({})).unwrap();
    let emf = other.execute("document.export", &json!({"format": "emf"})).unwrap();
    let emf = vectorcraft_format::base64_decode(emf["dataBase64"].as_str().unwrap()).unwrap();
    let offer = vec![(FREEHAND_9, b"damaged".to_vec()), (EMF, emf), (TEXT, b"words".to_vec()), (PNG, blue_png())];
    for way in WAYS {
        let p = paste(offer.clone(), way);
        assert_eq!(p.paths_and_images().1, 1, "{way:?}");
        assert!(p.said.starts_with(PICTURE_INSTEAD), "{way:?}: {}", p.said);
    }
}

/// A clipboard replaced while the worker looks for better art stops the paste: the preview of the
/// old copy is not pasted.
#[test]
fn a_clipboard_replaced_during_the_search_pastes_nothing() {
    let (mut app, _) = app();
    copy_rect(&mut app);
    app.services.clipboard_read_later = Some(Box::new(|_| {
        let mut first = true;
        Some(Box::new(move |_: &[&str]| {
            if std::mem::take(&mut first) {
                return Ok(Some(Flavor::new(EPS, PREVIEW_EPS.to_vec())));
            }
            Err(ClipboardReadError::OfferChanged)
        }))
    }));
    user_pastes(&mut app);
    assert_eq!(count(&app), 1, "only the copied rectangle");
    assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: the system clipboard changed"), "{}", app.ui.status);
}

/// Another app's copy between the read of a format that is passed over and the read of the next one
/// stops the paste, where each read opens the clipboard: the next format is not of the copy that
/// was on the clipboard. The passed-over format is art or a Craft copy, and the reads after it run
/// at once or as the paste worker gets to them. Without another copy the same formats paste.
#[test]
fn a_copy_made_after_a_format_was_passed_over_pastes_nothing() {
    let damaged = |mime| (mime, b"damaged".to_vec());
    let square = || (EPS, SQUARE_EPS.as_bytes().to_vec());
    let objects = {
        let (mut other, _) = app();
        copy_rect(&mut other);
        other.session.clipboard.to_objects_bundle().unwrap()
    };
    let cases: [(&str, &'static str, Offer, Offer); 7] = [
        ("a preview, then a copy with no vector format", EPS, vec![(EPS, PREVIEW_EPS.to_vec())], vec![(PNG, blue_png())]),
        ("a metafile after a preview", EPS, vec![(EPS, PREVIEW_EPS.to_vec())], vec![(EMF, circle_emf())]),
        ("an EPS after FreeHand data", FREEHAND_9, vec![damaged(FREEHAND_9)], vec![square()]),
        ("a picture after FreeHand data", FREEHAND_9, vec![damaged(FREEHAND_9)], vec![(PNG, blue_png())]),
        ("an EPS after a Craft copy", OBJECTS, vec![damaged(OBJECTS)], vec![square()]),
        ("a metafile after a Craft copy and a preview", EPS, vec![damaged(OBJECTS), (EPS, PREVIEW_EPS.to_vec())], vec![(EMF, circle_emf())]),
        ("a Craft copy after a private one", PRIVATE, vec![damaged(PRIVATE)], vec![(OBJECTS, objects)]),
    ];
    for (what, passed, before, after) in cases {
        for (way, defer) in [(Way::Command, false), (Way::Pictures, false), (Way::Pictures, true)] {
            for copied in [true, false] {
                let at = format!("{what}: {way:?}, deferred {defer}, another copy {copied}");
                let (mut app, board) = app();
                copy_rect(&mut app);
                // The first copy offers the same formats as the second.
                copy_elsewhere(&board, before.iter().chain(&after).cloned().collect());
                defer_reads(&board, defer);
                if copied {
                    copy_after_read_of(&board, passed, after.clone());
                }
                let said = paste_says(&mut app, way);
                let changed = said.starts_with("Couldn't paste from the clipboard: the system clipboard changed");
                assert_eq!(changed, copied, "{at}: {said}");
                assert_eq!(count(&app) == 1, copied, "{at}: only the copied rectangle: {said}");
            }
        }
    }
}

/// Another format that fails to read leaves the preview to paste.
#[test]
fn a_failed_read_after_a_preview_pastes_the_preview() {
    let (mut app, _) = app();
    app.services.clipboard_read_later = Some(Box::new(|_| {
        let mut first = true;
        Some(Box::new(move |_: &[&str]| {
            if std::mem::take(&mut first) {
                return Ok(Some(Flavor::new(EPS, PREVIEW_EPS.to_vec())));
            }
            Err(ClipboardReadError::Read(ClipboardError::Other("no metafile".into())))
        }))
    }));
    user_pastes(&mut app);
    assert_eq!(count(&app), 1, "{}", app.ui.status);
    assert!(app.ui.status.starts_with(PICTURE_INSTEAD), "{}", app.ui.status);
}

/// Paste asks the platform for each vector type that only some apps copy by a registered name,
/// takes it as art rather than as a picture, and loads it with its command.
#[test]
fn legacy_paths_and_freehand_data_have_platform_names() {
    for mime in FREEHAND.into_iter().chain([AICB]) {
        assert!(PASTE_ORDER.contains(&mime), "{mime}");
        assert!(registered_format(mime).is_some_and(|f| !f.windows.is_empty() && !f.macos.is_empty()), "{mime}");
        assert!(!imports_as_image(mime), "{mime}");
        assert_eq!(engine_flavour(Flavor::new(mime.to_string(), vec![1])).map(|f| f.mime), Some(mime));
    }
    assert_eq!(import_command(&Flavour { mime: FREEHAND_9, data: vec![1] }, None).0, "clipboard.importFreeHand");
    assert_eq!(import_command(&Flavour { mime: AICB, data: vec![1] }, None).0, "clipboard.importEps");
    assert!(registered_format(SVG).is_none());
}

#[test]
fn an_emf_from_another_app_pastes_as_vectors_ahead_of_its_bitmap() {
    let (mut app, board) = app();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    other.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let emf = other.execute("document.export", &json!({"format": "emf"})).unwrap();
    let emf = vectorcraft_format::base64_decode(emf["dataBase64"].as_str().unwrap()).unwrap();
    let flavour = Flavour { mime: EMF, data: emf.clone() };
    assert_eq!(import_command(&flavour, None).0, "clipboard.importEmf");
    copy_elsewhere(&board, vec![(PNG, blue_png()), (EMF, emf)]);
    run(&mut app, "edit.paste", json!({}));
    let p = pasted(&app);
    assert!(!p.is_empty() && p.iter().all(|n| !matches!(n.kind, NodeKind::Image(_))), "{p:?}");
    let b = p[0].geometric_bounds().unwrap();
    assert!((b.width() - 30.0).abs() < 0.05, "{b:?}");
}

/// A 30 pt red square, as an EPS written by hand from the EPSF specification.
const SQUARE_EPS: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor\nnewpath 10 10 moveto 40 10 lineto 40 40 lineto 10 40 lineto closepath fill\nshowpage\n%%EOF\n";

/// An EPS another app copied (an equation editor's, a drawing app's) pastes as editable paths, not
/// as the bitmap or the text beside it, and not as what was copied in the app before (#1499).
#[test]
fn an_eps_from_another_app_pastes_as_vectors() {
    let (mut app, board) = app();
    crate::tests_sysclip::copy_rect(&mut app);
    let eps = SQUARE_EPS.as_bytes().to_vec();
    assert_eq!(import_command(&Flavour { mime: EPS, data: eps.clone() }, None).0, "clipboard.importEps");
    copy_elsewhere(&board, vec![(PNG, blue_png()), (TEXT, b"x = 1".to_vec()), (EPS, eps.clone())]);
    run(&mut app, "edit.paste", json!({}));
    let p = pasted(&app);
    assert!(!p.is_empty(), "something pasted");
    let path = |n: &vectorcraft_doc::Node| matches!(n.kind, NodeKind::Path { .. });
    let mut paths = vec![];
    p.iter().for_each(|n| n.walk(&mut |c| paths.extend(path(c).then(|| c.geometric_bounds().unwrap()))));
    assert_eq!(paths.len(), 1, "{p:?}");
    assert!((paths[0].width() - 30.0).abs() < 0.05 && (paths[0].height() - 30.0).abs() < 0.05, "{paths:?}");
    assert!(p.iter().all(|n| !matches!(n.kind, NodeKind::Image(_) | NodeKind::Text(_))), "{p:?}");
    // A PDF beside it is the better copy: the apps that offer both mean the same picture.
    assert!(PASTE_ORDER.iter().position(|m| *m == PDF) < PASTE_ORDER.iter().position(|m| *m == EPS));
    // Not PostScript: refused, nothing pasted over.
    let pdf = vectorcraft_format::base64_encode(b"%PDF-1.7");
    assert!(app.session.execute("clipboard.importEps", &json!({"dataBase64": pdf})).is_err());
    // An .eps file copied in a file manager is that flavour too (told by its bytes, not its name).
    assert_eq!(file_flavour("equation.eps", &eps, &PASTE_ORDER), Some(EPS));
    assert_eq!(file_flavour("equation.dat", &eps, &PASTE_ORDER), Some(EPS));
    assert_eq!(file_flavour("equation.eps", &eps, &[TEXT]), None);
}

/// A `.ai` copied in a file manager pastes the objects of its editing data, named and in their
/// layers' stacking order, not its page's.
#[test]
fn a_copied_ai_file_pastes_from_its_editing_data() {
    let file = ai::ai(&ai::sample_data(), ai::page_pdf());
    assert_eq!(file_flavour("art.ai", &file, &PASTE_ORDER), Some(AI));
    let (cmd, params) = import_command(&Flavour { mime: AI, data: file.clone() }, None);
    assert_eq!((cmd, &params["editingData"]), ("clipboard.importPdf", &json!(true)));
    let (mut app, _) = app();
    host_paste(&mut app, &crate::testing::ui_context(), Flavour { mime: AI, data: file }, egui::Modifiers::COMMAND);
    let names: Vec<String> = pasted(&app).iter().map(|n| n.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["Pair", "Ring", "Window", "Shaded", "", "Sub", ""]);
}

/// A DXF or DWG drawing or an HP-GL plot file copied in a file manager keeps its type through the
/// platform clipboard and pastes through `clipboard.importCad` as vector art.
#[test]
fn a_copied_cad_file_pastes_as_its_drawing() {
    for (mime, format) in [(DXF, "dxf"), (DWG, "dwg"), (HPGL, "hpgl")] {
        let (cmd, params) = import_command(&Flavour { mime, data: vec![1] }, None);
        assert_eq!((cmd, &params["format"]), ("clipboard.importCad", &json!(format)));
        assert!(!imports_as_image(mime), "{mime}");
        assert_eq!(engine_flavour(Flavor::new(mime.to_string(), vec![1])).map(|f| f.mime), Some(mime));
    }
    let plot = b"IN;SP1;PA0,0;PD1016,0,1016,1016,0,1016,0,0;PU;".to_vec();
    let (mut app, _) = app();
    host_paste(&mut app, &crate::testing::ui_context(), Flavour { mime: HPGL, data: plot }, egui::Modifiers::COMMAND);
    let p = pasted(&app);
    assert!(!p.is_empty() && p.iter().all(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Group { .. })), "{p:?}");
    let b = p[0].geometric_bounds().unwrap();
    assert!((b.width() - 72.0).abs() < 0.5, "an inch wide: {b:?}");
}
