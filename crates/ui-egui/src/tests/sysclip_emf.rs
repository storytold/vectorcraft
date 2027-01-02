//! Windows metafiles another app copied paste as vector art (M4.95, through the system clipboard
//! service of M4.57), and so do copied EPS, `.ai` and CAD drawing files. The cells a spreadsheet
//! copies beside such a picture paste in its place.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{ClipboardError, Flavor, URI_LIST};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{
    AI, AICB, DWG, DXF, EMF, EPS, FREEHAND, FREEHAND_8, FREEHAND_9, Flavour, HPGL, OBJECTS, PASTE_ORDER, PDF, PNG, PRIVATE, PUBLIC_ORDER, SVG, TEXT,
    file_flavour,
};
use vectorcraft_testkit::ai;

use crate::VectorcraftApp;
use crate::sysclip::{
    ClipboardReadError, FORMATS_ONLY, NO_ART_IN_FILES, PICTURE_INSTEAD, SystemPaste, engine_flavour, import_command, imports_as_image,
    registered_format,
};
use crate::tests_sysclip::{
    Board, app, blue_png, busy_after_text_read, capture_offers, copy_after_read_of, copy_before_next_text_read, copy_elsewhere, copy_rect, count,
    defer_public_reads, defer_reads, host_paste, pasted, run, set_busy, system_read,
};

include!("../tests/support/tests/sysclip_emf.rs");

/// Formats another app copied, by type.
type Offer = Vec<(&'static str, Vec<u8>)>;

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

/// The user's pastes read `board` whole on the paste worker, as on Windows.
fn read_on_the_worker(app: &mut VectorcraftApp, board: &Arc<Mutex<Board>>) {
    let board = Arc::clone(board);
    app.services.clipboard_read_later = Some(Box::new(move |_| {
        let board = Arc::clone(&board);
        Some(Box::new(move |mimes: &[&str]| {
            let board = board.lock().unwrap();
            let found = mimes.iter().find_map(|m| board.flavours.iter().find(|f| f.mime == *m));
            Ok(found.map(|f| Flavor::new(f.mime, f.data.clone())))
        }))
    }));
}

/// Copied files that are no art paste nothing and say so, however the paste reads the clipboard: neither
/// art copied in the app nor art pasted before pastes in their place. What is copied after them pastes,
/// the same art included.
#[test]
fn copied_files_without_art_paste_nothing() {
    let files =
        |names: &[&str]| -> Offer { vec![(URI_LIST, names.iter().map(|name| format!("file:///C:/{name}\r\n")).collect::<String>().into_bytes())] };
    let art = || -> Offer {
        let path = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M2 2h9v9h-9z"/></svg>"#;
        files(&["art.svg"]).into_iter().chain([(SVG, path.to_vec())]).collect()
    };
    for way in WAYS {
        let (mut app, board) = app();
        if way == Way::Worker {
            read_on_the_worker(&mut app, &board);
        }
        copy_rect(&mut app);
        for (step, (offer, added)) in [
            (files(&["note.bin"]), 0),
            (art(), 1),
            (files(&["note.bin"]), 0),
            (files(&["note.bin", "other.bin"]), 0),
            (files(&["folder/"]), 0),
            (art(), 1),
            (art(), 1),
            (vec![(TEXT, b"words".to_vec())], 1),
            (files(&["other.bin"]), 0),
        ]
        .into_iter()
        .enumerate()
        {
            let state = |app: &VectorcraftApp| (count(app), app.session.active().unwrap().history.undo.len());
            let (objects, steps) = state(&app);
            copy_elsewhere(&board, offer);
            let said = paste_says(&mut app, way);
            assert_eq!(state(&app), (objects + added, steps + added), "{way:?}, paste {step}: {said}");
            assert_eq!(said.contains(NO_ART_IN_FILES), added == 0, "{way:?}, paste {step}: {said}");
        }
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

/// What the read of the art left out shows in the status bar: one note as it is, and the first of
/// several with their count and all of them in the message's hover.
#[test]
fn a_paste_of_art_shows_what_was_left_out() {
    let laid_out_again = "FreeHand: text on a path was laid out again";
    for way in WAYS {
        let p = paste(vec![(FREEHAND_9, vectorcraft_freehand::synth::text_on_path("words", 9))], way);
        assert!(p.said.starts_with(laid_out_again), "{way:?}: {}", p.said);

        // FreeHand stores a line break as a vertical tab.
        let p = paste(vec![(FREEHAND_9, vectorcraft_freehand::synth::text_on_path("two\u{b}lines", 9))], way);
        assert!(p.said.starts_with(&format!("Pasted with 2 notes: {laid_out_again}")), "{way:?}: {}", p.said);
        let (status, notes) = p.app.ui.status_notes.as_ref().expect("the notes are kept");
        assert_eq!(*status, p.said, "{way:?}");
        for left_out in ["laid out again", "joined into one line"] {
            assert!(notes.iter().any(|note| note.contains(left_out)), "{way:?}: {notes:?}");
        }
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

/// The paste worker asks once for all the formats, and for the text beside the EPS it finds, which
/// could be the cells the EPS pictures. It asks for better vector art only after an EPS that can't
/// be read.
#[test]
fn the_worker_asks_again_only_after_art_that_cannot_be_read() {
    let p = paste(vec![(EPS, SQUARE_EPS.as_bytes().to_vec()), (EMF, circle_emf())], Way::Worker);
    assert_eq!(p.reads[1..], [vec![TEXT]], "{:?}", p.reads);
    let p = paste(vec![(EPS, PREVIEW_EPS.to_vec()), (EMF, circle_emf()), (TEXT, b"words".to_vec())], Way::Worker);
    // The clipboard's own formats: the next copied file is another picture.
    assert_eq!(p.reads[1..], [vec![TEXT], vec![FORMATS_ONLY, EMF, AICB]], "{:?}", p.reads);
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

/// A 30 pt ellipse, exported as `format`: the picture another app copied.
fn ellipse(format: &str) -> Vec<u8> {
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    other.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let file = other.execute("document.export", &json!({ "format": format })).unwrap();
    vectorcraft_format::base64_decode(file["dataBase64"].as_str().unwrap()).unwrap()
}

#[test]
fn an_emf_from_another_app_pastes_as_vectors_ahead_of_its_bitmap() {
    let (mut app, board) = app();
    let emf = ellipse("emf");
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
    assert_eq!(app.session.clipboard.import.number(), None, "a later copy in another app replaces it");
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

/// The ways Paste reads what another app copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// A script's paste reads every format at once.
    AtOnce,
    /// A Paste the user gives reads art and text at once and leaves a bitmap to the worker.
    ArtAtOnce,
    /// The worker reads the other formats after a copy that doesn't decode.
    AfterACopy,
    /// The worker reads everything from the offer (Windows).
    Worker,
}

const ROUTES: [Route; 4] = [Route::AtOnce, Route::ArtAtOnce, Route::AfterACopy, Route::Worker];

/// An app that pasted `flavours`, which another app copied, by `route`; `busy`: the clipboard's
/// text can't be read, as another app holds it.
fn paste_by(route: Route, mut flavours: Vec<(&'static str, Vec<u8>)>, busy: bool) -> VectorcraftApp {
    let (mut app, board) = app();
    if route == Route::AfterACopy {
        flavours.push((OBJECTS, b"not a bundle".to_vec()));
    }
    let offered: Vec<Flavor> = flavours.iter().map(|(mime, data)| Flavor::new(*mime, data.clone())).collect();
    copy_elsewhere(&board, flavours);
    set_busy(&board, busy);
    if route == Route::Worker {
        app.services.clipboard_read_later = Some(Box::new(move |_| {
            let offered = offered.clone();
            Some(Box::new(move |mimes: &[&str]| {
                if busy && mimes == [TEXT] {
                    return Err(ClipboardError::Busy.into());
                }
                Ok(mimes.iter().find_map(|m| offered.iter().find(|f| *f.mime == **m).cloned()))
            }))
        }));
    }
    if let Some(flavour) = system_read(&mut app, route != Route::AtOnce).unwrap() {
        app.adopt_flavour(&flavour, None).unwrap();
    }
    app.session.execute("edit.paste", &json!({})).unwrap();
    app
}

/// The pasted type objects' text, in order.
fn pasted_type(app: &VectorcraftApp) -> Vec<String> {
    let mut texts = vec![];
    for n in pasted(app) {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind {
                texts.push(t.plain_text());
            }
        });
    }
    texts
}

/// What pasted is the 30 pt vector picture: not the bitmap or the text beside it.
fn assert_pasted_the_picture(app: &VectorcraftApp, at: &str) {
    let p = pasted(app);
    let (mut others, mut drawn) = (0, false);
    for n in &p {
        n.walk(&mut |c| match &c.kind {
            NodeKind::Image(_) | NodeKind::Text(_) => others += 1,
            NodeKind::Path { .. } => {
                drawn |= c.geometric_bounds().is_some_and(|b| (b.width() - 30.0).abs() < 0.05 && (b.height() - 30.0).abs() < 0.05);
            }
            _ => {}
        });
    }
    assert!(others == 0 && drawn, "{at}: {p:?}");
}

/// Cells copied from a desktop spreadsheet are tab-separated text beside a vector picture and a
/// bitmap of the cells: two rows are enough for the text to win and paste as a table.
#[test]
fn cells_from_a_desktop_spreadsheet_paste_as_a_table_ahead_of_their_picture() {
    for (mime, picture) in [(EMF, ellipse("emf")), (PDF, ellipse("pdf")), (EPS, SQUARE_EPS.as_bytes().to_vec()), (EPS, PREVIEW_EPS.to_vec())] {
        for route in ROUTES {
            let cells = b"Item\tQty\r\nApples\t3\r\n".to_vec();
            let app = paste_by(route, vec![(PNG, blue_png()), (mime, picture.clone()), (TEXT, cells)], false);
            assert_eq!(pasted_type(&app), ["Item", "Qty", "Apples", "3"], "{mime}, {route:?}");
        }
    }
}

/// One row of cells beside a vector picture pastes the picture. Neither the line breaks at its end
/// nor one in a quoted cell makes a second row.
#[test]
fn one_row_of_cells_beside_a_vector_picture_pastes_as_the_picture() {
    let emf = ellipse("emf");
    for row in ["Item\tQty", "Item\tQty\r\n", "Item\tQty\r\n\r\n", "\"Two\nlines\"\t2\r\n"] {
        for route in ROUTES {
            let app = paste_by(route, vec![(PNG, blue_png()), (EMF, emf.clone()), (TEXT, row.as_bytes().to_vec())], false);
            assert_pasted_the_picture(&app, &format!("{row:?}, {route:?}"));
        }
    }
}

/// One row of cells with no vector picture beside it still pastes as a table, also beside a bitmap.
#[test]
fn one_row_of_cells_without_a_vector_picture_pastes_as_a_table() {
    for bitmap in [None, Some((PNG, blue_png()))] {
        for route in ROUTES {
            let at = format!("bitmap: {}, {route:?}", bitmap.is_some());
            let flavours = bitmap.clone().into_iter().chain([(TEXT, b"Item\tQty\r\n".to_vec())]).collect();
            let app = paste_by(route, flavours, false);
            assert_eq!(pasted_type(&app), ["Item", "Qty"], "{at}");
        }
    }
}

/// A vector picture with no text, or with text that is not a table, beside it (a drawing app's
/// copy) pastes the picture. Neither SVG markup nor pictures' markup is a table, though each has
/// tabs that would split it into columns.
#[test]
fn a_vector_picture_beside_text_that_is_not_a_table_pastes_as_the_picture() {
    let emf = ellipse("emf");
    for text in [
        None,
        Some("Ellipse 30 x 30"),
        Some("one\ntwo"),
        Some("\tindented\n\tlines"),
        Some("<svg\tQty\nItem\t2"),
        Some("<img\tsrc=\"a.png\">\n<img\tsrc=\"b.png\">"),
    ] {
        for route in ROUTES {
            let mut flavours = vec![(PNG, blue_png()), (EMF, emf.clone())];
            flavours.extend(text.map(|t| (TEXT, t.as_bytes().to_vec())));
            let app = paste_by(route, flavours, false);
            assert_pasted_the_picture(&app, &format!("{text:?}, {route:?}"));
        }
    }
}

/// SVG stays ahead of a table beside it.
#[test]
fn an_svg_beside_cells_pastes_as_the_svg() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    for route in ROUTES {
        let app = paste_by(route, vec![(SVG, svg.as_bytes().to_vec()), (TEXT, b"a\tb\nc\td".to_vec())], false);
        let p = pasted(&app);
        assert!(!p.is_empty() && p.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })), "{route:?}: {p:?}");
    }
}

/// Without a change counter, cells paste as a table once the picture and the text have both been
/// read again.
#[test]
fn cells_ahead_of_their_picture_need_no_change_counter() {
    for route in [Route::AtOnce, Route::ArtAtOnce, Route::AfterACopy] {
        let (mut app, board) = app();
        app.services.clipboard_changes = None;
        let mut flavours = vec![(EMF, ellipse("emf")), (TEXT, b"a\tb\nc\td".to_vec())];
        flavours.extend((route == Route::AfterACopy).then(|| (OBJECTS, b"not a bundle".to_vec())));
        copy_elsewhere(&board, flavours);
        if let Some(flavour) = system_read(&mut app, route != Route::AtOnce).unwrap() {
            app.adopt_flavour(&flavour, None).unwrap();
        }
        app.session.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(pasted_type(&app), ["a", "b", "c", "d"], "{route:?}");
    }
}

/// Another app copies an SVG with cells beside it after Paste read a vector picture and before it
/// reads the text. The cells are not that picture's, and alone they would come after the SVG: Paste
/// takes the picture it read. After a Craft copy it couldn't decode, which the SVG replaced, it
/// pastes nothing and says that the clipboard changed.
#[test]
fn cells_copied_after_the_picture_was_read_do_not_replace_it() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    for counter in [true, false] {
        for route in [Route::AtOnce, Route::ArtAtOnce, Route::AfterACopy] {
            let at = format!("counter {counter}, {route:?}");
            let (mut app, board) = app();
            if !counter {
                app.services.clipboard_changes = None;
            }
            let mut flavours = vec![(EMF, ellipse("emf"))];
            flavours.extend((route == Route::AfterACopy).then(|| (OBJECTS, b"not a bundle".to_vec())));
            copy_elsewhere(&board, flavours);
            copy_before_next_text_read(&board, vec![(SVG, svg.to_vec()), (TEXT, b"a\tb\nc\td".to_vec())]);
            let read = system_read(&mut app, route != Route::AtOnce).map(|flavour| flavour.map(|f| f.mime));
            if route == Route::AfterACopy {
                assert_eq!(read, Err("the system clipboard changed. Try pasting again.".to_string()), "{at}");
                continue;
            }
            assert_eq!(read, Ok(None), "{at}: the picture was read at once");
            app.session.execute("edit.paste", &json!({})).unwrap();
            assert_pasted_the_picture(&app, &at);
        }
    }
}

/// The worker reads the picture after the cells: after a copy made in between, neither those cells
/// nor the later copy's picture pastes. With nothing copied in between, or the same cells beside the
/// later picture, the cells paste.
#[test]
fn cells_read_before_a_later_copys_picture_paste_nothing() {
    for (copied_text, cells_paste) in
        [(None, true), (Some(None), false), (Some(Some("Ellipse")), false), (Some(Some("e\tf\ng\th")), false), (Some(Some("a\tb\nc\td")), true)]
    {
        let (mut app, board) = app();
        defer_public_reads(&board);
        copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (EMF, ellipse("emf")), (TEXT, b"a\tb\nc\td".to_vec())]);
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
        if let Some(text) = copied_text {
            let beside = text.map(|t: &str| (TEXT, t.as_bytes().to_vec()));
            copy_elsewhere(&board, [(EMF, ellipse("emf"))].into_iter().chain(beside).collect());
        }
        let read = work().0.map(|f| f.map(|f| f.into_flavour().mime));
        if cells_paste {
            assert_eq!(read, Ok(Some(TEXT)), "{copied_text:?}");
        } else {
            let error = read.expect_err("a later copy's picture");
            assert_eq!(error, "the system clipboard changed. Try pasting again.", "{copied_text:?}");
        }
    }
    // When the text can't be read again, nothing shows whose picture it is.
    let (mut app, board) = app();
    defer_public_reads(&board);
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (EMF, ellipse("emf")), (TEXT, b"a\tb\nc\td".to_vec())]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    set_busy(&board, true);
    let error = work().0.map(|f| f.map(|f| f.into_flavour().mime)).expect_err("the text is busy");
    assert_eq!(error, "another app is using the clipboard. Try pasting again.");
}

/// Another app opens the clipboard before the formats or the text can be asked for again, and the
/// change counter shows that nothing was copied. Only a picture needs that check, so it fails the
/// paste; an SVG, FreeHand's data or legacy paths beside the cells, or cells alone, paste.
#[test]
fn a_busy_check_of_the_cells_fails_only_a_picture() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    let busy = Err("another app is using the clipboard. Try pasting again.".to_string());
    for mimes in [PUBLIC_ORDER, &[TEXT]] {
        for (art, expected) in [
            (Some((SVG, svg.to_vec())), Ok(Some(SVG))),
            (Some((FREEHAND_9, vectorcraft_freehand::synth::demo())), Ok(Some("art"))),
            (Some((AICB, LEGACY_PATHS.to_vec())), Ok(Some("art"))),
            (None, Ok(Some(TEXT))),
            (Some((EMF, ellipse("emf"))), busy.clone()),
            (Some((PDF, ellipse("pdf"))), busy.clone()),
            (Some((EPS, SQUARE_EPS.as_bytes().to_vec())), busy.clone()),
        ] {
            let at = format!("{:?}, busy: {mimes:?}", art.as_ref().map(|(mime, _)| *mime));
            let (mut app, board) = app();
            busy_after_text_read(&board, mimes);
            let copied = [(OBJECTS, b"not a bundle".to_vec()), (TEXT, b"a\tb\nc\td".to_vec())];
            copy_elsewhere(&board, copied.into_iter().chain(art).collect());
            let work = app.adopt_system_clipboard_or_defer(true).expect(&at).expect("work for the worker");
            let kind = |paste| match paste {
                SystemPaste::Art(_) => "art",
                other => other.into_flavour().mime,
            };
            assert_eq!(work().0.map(|paste| paste.map(kind)), expected, "{at}");
        }
    }
}

/// Another app copies an SVG after Paste read the cells and before the worker reads the formats. The SVG
/// pastes whether or not the check of the cells was busy: nothing of the earlier copy pastes with it. The
/// host can't capture the offer here.
#[test]
fn an_svg_copied_before_the_worker_reads_pastes_alone() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    for busy in [false, true] {
        for beside in [None, Some((TEXT, b"e\tf\ng\th".to_vec()))] {
            let at = format!("busy: {busy}, text beside it: {}", beside.is_some());
            let (mut app, board) = app();
            defer_public_reads(&board);
            if busy {
                busy_after_text_read(&board, PUBLIC_ORDER);
            }
            copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (EMF, ellipse("emf")), (TEXT, b"a\tb\nc\td".to_vec())]);
            let work = app.adopt_system_clipboard_or_defer(true).expect(&at).expect("work for the worker");
            copy_elsewhere(&board, [(SVG, svg.to_vec())].into_iter().chain(beside).collect());
            let read = work().0.expect(&at).expect("the SVG").into_flavour();
            assert_eq!((read.mime, read.data.as_slice()), (SVG, svg.as_slice()), "{at}");
        }
    }
}

/// Where the host captures the offer, a paste fails when another copy replaced it before the worker read
/// it. A replacement with the same text as the captured offer still pastes.
#[test]
fn a_paste_read_from_a_later_copy_fails_where_the_offer_is_captured() {
    let svg = (SVG, br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#.to_vec());
    let (words, other) = ((TEXT, b"words".to_vec()), (TEXT, b"other words".to_vec()));
    let undecodable = (OBJECTS, b"not a bundle".to_vec());
    let picture = (PNG, blue_png());
    let art = vec![undecodable.clone(), svg.clone(), words.clone()];
    for (at, copied, later, pastes) in [
        ("nothing copied since", art.clone(), None, true),
        ("an SVG without text", art.clone(), Some(vec![svg.clone()]), false),
        ("an SVG beside other text", art.clone(), Some(vec![svg.clone(), other]), false),
        ("the same copy again", art.clone(), Some(vec![svg.clone(), words]), true),
        ("a picture after a picture", vec![picture.clone()], Some(vec![picture.clone()]), false),
        ("the clipboard's text after the formats are gone", art, Some(vec![(TEXT, b"other words".to_vec())]), false),
    ] {
        let (mut app, board) = app();
        capture_offers(&mut app, &board);
        defer_public_reads(&board);
        copy_elsewhere(&board, copied);
        let work = app.adopt_system_clipboard_or_defer(true).expect(at).expect("work for the worker");
        if let Some(later) = later {
            copy_elsewhere(&board, later);
        }
        let read = work().0.map(|paste| paste.is_some());
        let expected = if pastes { Ok(true) } else { Err("the system clipboard changed. Try pasting again.".to_string()) };
        assert_eq!(read, expected, "{at}");
    }
}

#[test]
fn a_picture_read_in_place_of_its_address_checks_the_captured_offer() {
    let (mut app, board) = app();
    capture_offers(&mut app, &board);
    {
        let mut b = board.lock().unwrap();
        b.defer_bitmap_read = true;
        b.omit_bitmap_observation = true;
    }
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/cat.png".to_vec()), (PNG, blue_png())]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/dog.png".to_vec()), (PNG, blue_png())]);

    assert_eq!(work().0.err().as_deref(), Some("the system clipboard changed. Try pasting again."));
}

#[test]
fn a_replacement_picture_that_empties_the_clipboard_when_read_fails_to_paste() {
    let (mut app, board) = app();
    capture_offers(&mut app, &board);
    defer_public_reads(&board);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    copy_after_read_of(&board, PNG, vec![]);

    assert_eq!(work().0.err().as_deref(), Some("the system clipboard changed. Try pasting again."));
    assert!(board.lock().unwrap().flavours.is_empty(), "emptied once the replacement was read");
}

/// A copy from another Craft app that replaced the one a paste was given for does not paste either.
#[test]
fn craft_objects_from_a_later_copy_fail_where_the_offer_is_captured() {
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = other.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    other.execute("select.set", &json!({"ids": [id]})).unwrap();
    other.execute("edit.copy", &json!({})).unwrap();
    let objects = vec![(OBJECTS, other.clipboard.to_objects_bundle().unwrap())];
    for replaced in [false, true] {
        let (mut app, board) = app();
        capture_offers(&mut app, &board);
        defer_reads(&board, true);
        copy_elsewhere(&board, objects.clone());
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
        if replaced {
            copy_elsewhere(&board, objects.clone());
        }
        let read = work().0.map(|paste| matches!(paste, Some(SystemPaste::Copy(_))));
        let expected = if replaced { Err("the system clipboard changed. Try pasting again.".to_string()) } else { Ok(true) };
        assert_eq!(read, expected, "replaced: {replaced}");
    }
}

/// An app that empties the clipboard once its copy is read, and text read as the paste was given, paste
/// where the host captures the offer.
#[test]
fn an_emptied_clipboard_and_text_already_read_paste_where_the_offer_is_captured() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    let (mut app, board) = app();
    capture_offers(&mut app, &board);
    defer_public_reads(&board);
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (SVG, svg.to_vec())]);
    copy_after_read_of(&board, SVG, vec![]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    assert_eq!(work().0.unwrap().map(|paste| paste.into_flavour().mime), Some(SVG));
    assert!(board.lock().unwrap().flavours.is_empty(), "emptied once it was read");

    let (mut app, board) = self::app();
    capture_offers(&mut app, &board);
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (TEXT, b"words".to_vec())]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    assert_eq!(work().0.unwrap().map(|paste| paste.into_flavour().data), Some(b"words".to_vec()));
}

/// Text a worker reads for a value box is the text on the clipboard as the paste was given: another copy
/// made before the read fails it, and an app that replaces or takes back its copy once it is read does not.
#[test]
fn text_read_later_is_from_the_offer_the_paste_captured() {
    let text = |t: &str| (TEXT, t.as_bytes().to_vec());
    for (at, later, expected) in [
        ("nothing copied since", None, Ok(Some(b"12 pt".to_vec()))),
        ("other text", Some(vec![text("90 pt")]), Err(ClipboardReadError::OfferChanged)),
        ("a picture", Some(vec![(PNG, blue_png())]), Err(ClipboardReadError::OfferChanged)),
    ] {
        let (mut app, board) = app();
        capture_offers(&mut app, &board);
        defer_public_reads(&board);
        copy_elsewhere(&board, vec![text("12 pt")]);
        let mut read = app.read_text_later();
        if let Some(later) = later {
            copy_elsewhere(&board, later);
        }
        assert_eq!(read(&[TEXT]).map(|f| f.map(|f| f.data)), expected, "{at}");
    }
    for rewritten in [vec![], vec![text("12 pt")]] {
        let (mut app, board) = app();
        capture_offers(&mut app, &board);
        defer_public_reads(&board);
        copy_elsewhere(&board, vec![text("12 pt")]);
        copy_after_read_of(&board, TEXT, rewritten);
        let read = app.read_text_later()(&[TEXT]);
        assert_eq!(read.map(|f| f.map(|f| f.data)), Ok(Some(b"12 pt".to_vec())), "rewritten once it was read");
        assert!(board.lock().unwrap().copy_after_type.is_none(), "the worker read the text");
    }
}

/// Another app copies cells after Paste asked for the formats of an earlier copy, and then holds the
/// clipboard open: nothing of the earlier copy pastes, with and without a change counter.
#[test]
fn a_busy_check_of_later_cells_pastes_nothing_of_the_earlier_copy() {
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = other.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].clone();
    other.execute("select.set", &json!({"ids": [id]})).unwrap();
    other.execute("edit.copy", &json!({})).unwrap();
    let decodes = (OBJECTS, other.clipboard.to_objects_bundle().unwrap());
    let undecodable = (OBJECTS, b"not a bundle".to_vec());
    for counter in [true, false] {
        for earlier in [
            vec![undecodable.clone(), (PNG, blue_png())],
            vec![undecodable.clone(), (PNG, blue_png()), (TEXT, b"https://example.com/picture.png".to_vec())],
            vec![undecodable.clone(), (SVG, b"<svg/>".to_vec())],
            vec![decodes.clone(), (PNG, blue_png())],
        ] {
            let at = format!("counter {counter}, {:?}", earlier.iter().map(|(mime, data)| (*mime, data.len())).collect::<Vec<_>>());
            let (mut app, board) = app();
            if !counter {
                app.services.clipboard_changes = None;
            }
            busy_after_text_read(&board, PUBLIC_ORDER);
            copy_elsewhere(&board, earlier);
            copy_before_next_text_read(&board, vec![(TEXT, b"a\tb\nc\td".to_vec())]);
            let error = app.adopt_system_clipboard_or_defer(true).err();
            assert_eq!(error.as_deref(), Some("Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again."), "{at}");
        }
    }
}

/// Another app holds the clipboard open after the cells were read and then empties it: Paste reports
/// that the clipboard was busy, whatever it finds once the worker reads the formats.
#[test]
fn a_busy_check_of_cells_that_are_then_gone_reports_the_busy_clipboard() {
    let (mut app, board) = app();
    defer_public_reads(&board);
    busy_after_text_read(&board, PUBLIC_ORDER);
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec()), (EMF, ellipse("emf")), (TEXT, b"a\tb\nc\td".to_vec())]);
    let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("work for the worker");
    copy_elsewhere(&board, vec![]);
    let error = work().0.map(|f| f.map(|f| f.into_flavour().mime)).expect_err("the clipboard was busy");
    assert_eq!(error, "another app is using the clipboard. Try pasting again.");
}

/// When another app keeps the text beside a vector picture from being read, the picture, which is
/// read already, pastes.
#[test]
fn a_vector_picture_whose_text_is_busy_pastes() {
    let emf = ellipse("emf");
    for route in ROUTES {
        let app = paste_by(route, vec![(EMF, emf.clone()), (TEXT, b"a\tb\nc\td".to_vec())], true);
        assert_pasted_the_picture(&app, &format!("{route:?}"));
    }
}
