//! Windows metafiles another app copied paste as vector art (M4.95, through the system clipboard
//! service of M4.57), and so do copied EPS, `.ai` and CAD drawing files. The cells a spreadsheet
//! copies beside such a picture paste in its place.

use craft::platform::clipboard::{ClipboardError, Flavor};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{
    AI, DWG, DXF, EMF, EPS, Flavour, HPGL, OBJECTS, PASTE_ORDER, PDF, PNG, PUBLIC_ORDER, SVG, TEXT, file_flavour,
};
use vectorcraft_testkit::ai;

use crate::VectorcraftApp;
use crate::sysclip::{engine_flavour, import_command, imports_as_image};
use crate::tests_sysclip::{
    app, blue_png, busy_after_text_read, copy_before_next_text_read, copy_elsewhere, defer_public_reads, host_paste, pasted, run, set_busy,
    system_read,
};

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
    for (mime, picture) in [(EMF, ellipse("emf")), (PDF, ellipse("pdf")), (EPS, SQUARE_EPS.as_bytes().to_vec())] {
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
/// takes the picture it read, or the SVG when the worker reads the formats again, and no table.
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
            let flavour = system_read(&mut app, route != Route::AtOnce).unwrap();
            if route == Route::AfterACopy {
                assert_eq!(flavour.map(|f| f.mime), Some(SVG), "{at}");
                continue;
            }
            assert!(flavour.is_none(), "{at}: the picture was read at once");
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
/// paste; an SVG beside the cells, or cells alone, paste.
#[test]
fn a_busy_check_of_the_cells_fails_only_a_picture() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30"/></svg>"#;
    let busy = Err("another app is using the clipboard. Try pasting again.".to_string());
    for mimes in [PUBLIC_ORDER, &[TEXT]] {
        for (art, expected) in [
            (Some((SVG, svg.to_vec())), Ok(Some(SVG))),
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
            assert_eq!(work().0.map(|f| f.map(|f| f.into_flavour().mime)), expected, "{at}");
        }
    }
}

/// Another app copies an SVG after Paste read the cells and before the worker reads the formats. The SVG
/// pastes whether or not the check of the cells was busy: nothing of the earlier copy pastes with it.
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
