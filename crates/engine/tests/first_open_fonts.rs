//! Files opened while the first scan of the installed fonts is still running: they open at once,
//! their type is laid out again when the scan ends, and what writes a document out waits for it.
//! A binary of its own, with one test that looks fonts up: it holds the scan, and there is one per
//! process.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craft_geom::{Affine, Point};
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_doc::dimension::{Dimension, DimensionMode, DimensionOptions};
use vectorcraft_doc::{
    CharStyle, ColorMode, CompositeFont, CompositePart, CompositeParts, Document, ImageBlob, LinkInfo, Node, NodeKind, PlacedDocument, TextObject,
    placed_document,
};
use vectorcraft_engine::cmd::{clipboard, fileio};
use vectorcraft_engine::{DocState, EngineError, Session, waits_for_fonts};
use vectorcraft_testkit::pdf::{PdfPage, pdf};
use vectorcraft_testkit::wait_until;
use vectorcraft_text::test_fonts::{hold_global_scan, named_copy};
use vectorcraft_text::{FontDb, FontWait, for_each_text};

const FAMILY: &str = "Late Scan Sans";
/// The PostScript name the FreeHand file asks for: the reader gives type without a style this one.
const FREEHAND_FONT: &str = "Times";

/// A native file with one line of type in [`FAMILY`].
fn type_file() -> Vec<u8> {
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let mut t = TextObject::point(Point::ZERO, "Wide words", CharStyle { font_family: FAMILY.into(), ..Default::default() });
    t.xf = Affine::translate((20.0, 60.0));
    let id = doc.alloc_id();
    doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    vectorcraft_format::save_file(&doc)
}

fn placed_type(key: &str) -> PlacedDocument {
    PlacedDocument {
        link: LinkInfo::new("/art/placed.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 300.0,
        height: 200.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    }
}

/// A native file with type only in its placed document.
fn placed_type_file() -> Vec<u8> {
    let mut doc = Document::new(300.0, 200.0);
    let placed = placed_type("first-open-hosted-type");
    doc.images.insert(placed.key.clone(), ImageBlob::new("application/json", type_file()));
    let id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
    vectorcraft_format::save_file(&doc)
}

/// A native file without type and with a composite font.
fn composite_file() -> Vec<u8> {
    let mut doc = Document::new(100.0, 100.0);
    let part = CompositePart::new(FAMILY, "Regular");
    doc.composite_fonts.push(CompositeFont { name: "Mixed".into(), parts: CompositeParts::all(part), custom: vec![] });
    vectorcraft_format::save_file(&doc)
}

/// A CMYK native file whose dimension has RGB art, so opening it draws the dimension again.
fn dimension_file() -> Vec<u8> {
    let mut doc = Document::new(300.0, 200.0);
    (doc.color_mode, doc.dimensions) = (ColorMode::Cmyk, true);
    let (layer, label, id) = (doc.layers[0].id, doc.alloc_id(), doc.alloc_id());
    let fill = Paint::solid(vectorcraft_color::Color::rgb8(200, 0, 0));
    let old = TextObject::point(Point::ZERO, "100 pt", CharStyle { font_family: FAMILY.into(), fill, ..Default::default() });
    let children = vec![Arc::new(Node::new(label, NodeKind::Text(Box::new(old))))];
    let mut group = Node::new(id, NodeKind::Group { children, clip: false });
    group.extras_mut().dimension = Some(Box::new(Dimension {
        mode: DimensionMode::Linear,
        a: Point::new(20.0, 100.0),
        b: Point::new(120.0, 100.0),
        vertex: Point::ZERO,
        offset: 20.0,
        length: 100.0,
        options: DimensionOptions { font_family: FAMILY.into(), ..Default::default() },
        source: None,
        orientation: Default::default(),
        moved: None,
        inks: Default::default(),
    }));
    doc.insert(Some(layer), usize::MAX, group).unwrap();
    vectorcraft_format::save_file(&doc)
}

/// Does one of the reads of [`settled_by_the_installed_fonts`].
type Settle = Box<dyn FnOnce() + Send>;

/// Reads that keep what they find by the installed fonts, each with what it reads. `folder` is where
/// their files go.
fn settled_by_the_installed_fonts(folder: &std::path::Path) -> Vec<(&'static str, Settle)> {
    std::fs::write(folder.join("Mobile.vectorcraft"), composite_file()).unwrap();
    let profiles = folder.to_path_buf();
    let packaged = folder.join("Packaged");
    std::fs::create_dir_all(packaged.join("Fonts")).unwrap();
    let packaged = packaged.join("type.vectorcraft");
    std::fs::write(&packaged, type_file()).unwrap();
    let placed = placed_type("first-open-placed");
    vec![
        (
            "a composite font",
            Box::new(|| {
                open(&mut Session::new(), "composite.vectorcraft", &composite_file());
            }),
        ),
        (
            "a dimension drawn again",
            Box::new(|| {
                open(&mut Session::new(), "dimension.vectorcraft", &dimension_file());
            }),
        ),
        (
            "the read that comes before a file with a dimension to draw again opens",
            Box::new(|| {
                fileio::read_for_open("dimension.vectorcraft", &dimension_file(), None, &json!({}), false, false).unwrap();
            }),
        ),
        (
            "type copied while its FreeHand font name is still to be looked up",
            Box::new(|| {
                let mut s = Session::new();
                open(&mut s, "type.fh8", &vectorcraft_freehand::synth::repeated_paragraph("Two lines", 1));
                let st = s.doc().unwrap();
                let mut type_id = None;
                st.doc.walk(|n| type_id = type_id.or_else(|| matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
                let clip = clipboard::Clipboard::of_type(st, type_id.unwrap(), None).unwrap();
                assert_eq!(clip.type_range.unwrap().runs[0].style.font_family, FAMILY);
            }),
        ),
        (
            "a New Document profile",
            Box::new(move || {
                let mut s = Session::new();
                s.attach_new_doc_profiles(profiles);
                s.execute("file.new", &json!({"profile": "Mobile"})).unwrap();
            }),
        ),
        (
            "the fonts a document next to a Fonts folder lacks",
            Box::new(move || {
                Session::new().execute("document.open", &json!({"path": packaged, "loadDocumentFonts": true})).unwrap();
            }),
        ),
        (
            "FreeHand type on the clipboard",
            Box::new(|| {
                clipboard::read_art(clipboard::FREEHAND_9, &vectorcraft_freehand::synth::repeated_paragraph("Two lines", 1)).unwrap();
            }),
        ),
        ("a placed document", Box::new(move || drop(placed_document::read(&placed, &Arc::new(type_file()))))),
    ]
}

/// Open the file `bytes` → the document's uid.
fn open(s: &mut Session, name: &str, bytes: &[u8]) -> u64 {
    s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
    s.doc().unwrap().uid
}

fn document(s: &Session, uid: u64) -> &DocState {
    s.documents().iter().find(|st| st.uid == uid).expect("the document is open")
}

/// The one type object of the document `uid`.
fn text(s: &Session, uid: u64) -> TextObject {
    let mut found = vec![];
    for_each_text(&document(s, uid).doc, |t| found.push(t.clone()));
    assert_eq!(found.len(), 1);
    found.remove(0)
}

fn width(t: &TextObject) -> f64 {
    t.cached_bounds.expect("measured").width()
}

fn font(t: &TextObject) -> (&str, &str) {
    (&t.runs[0].style.font_family, &t.runs[0].style.font_style)
}

/// A session, as the app's, with a script palette whose button logs the width of the active document's
/// type → the palette's id.
fn with_measuring_palette() -> (Session, u64) {
    let mut s = Session::new();
    s.script_frames = true;
    let source = "#targetengine measuring\nvar p = new Window('palette'); var b = p.add('button', undefined, 'Measure'); \
                  b.onClick = function () { var r = app.activeDocument.textFrames[0].geometricBounds; vc.log(String(r[2] - r[0])); }; p.show();";
    s.execute("script.run", &json!({"source": source, "name": "measure.js"})).unwrap();
    script_report(&mut s);
    let id = s.script_palettes()[0].id;
    (s, id)
}

/// The report of the script run under way, which is pumped to its end.
fn script_report(s: &mut Session) -> serde_json::Value {
    (0..10_000).find_map(|_| s.script_pump()).expect("the run ends").unwrap()
}

#[test]
fn a_file_opened_during_the_font_scan_is_laid_out_again_when_the_scan_ends() {
    let dir = vectorcraft_testkit::TempDir::new("first-open-fonts");
    std::fs::write(dir.join("Late.ttf"), named_copy(true, (FAMILY, "Regular", "Version 1.000", FREEHAND_FONT)).unwrap()).unwrap();
    let held = hold_global_scan(vec![dir.to_path_buf()]).expect("no font has been looked up yet");
    let db = FontDb::global();
    let mut s = Session::new();

    // Without type, a file opens without waiting even where lookups wait.
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="20" height="20" fill="#f00"/></svg>"##;
    let plain = [
        open(&mut s, "plain.svg", svg),
        open(&mut s, "plain.pdf", &pdf(&[PdfPage::new(100.0, 80.0, "0 0 1 rg 10 10 20 20 re f")], None)),
        open(&mut s, "plain.vectorcraft", &vectorcraft_format::save_file(&Document::new(100.0, 100.0))),
    ];
    assert!(!db.installed_fonts_ready(), "a file without type waited for the scan");

    // As the app's window does it: type opens in the fonts there are.
    let loading = Arc::new(AtomicBool::new(false));
    let _window = FontWait::default().not_waiting().noting(loading.clone()).enter();
    let native = open(&mut s, "type.vectorcraft", &type_file());
    open(&mut s, "host.vectorcraft", &placed_type_file());
    let freehand = open(&mut s, "type.fh8", &vectorcraft_freehand::synth::repeated_paragraph("Two lines", 1));
    let closed = open(&mut s, "closed.vectorcraft", &type_file());
    s.execute("file.close", &json!({})).unwrap();
    assert!(!db.installed_fonts_ready() && !loading.load(Ordering::Acquire), "a file with type waited for the scan");
    assert!(s.awaits_fonts());
    let stood_in = width(&text(&s, native));
    assert_eq!(font(&text(&s, freehand)).0, FREEHAND_FONT, "the name is kept until it can be looked up");

    // Work that is given a document can start on one without type, and waits until type is laid out again.
    let front = s.active_index().unwrap();
    for index in 0..s.documents().len() {
        s.set_active(index);
        let uid = s.doc().unwrap().uid;
        assert_eq!(s.try_finish_fonts().unwrap(), plain.contains(&uid), "document {index}");
    }
    s.set_active(front);
    let before: Vec<_> = s.documents().iter().map(|st| (st.uid, st.revision, st.revision_but_for_type(), st.content_stamp())).collect();
    // So does a click in a script's palette, which its handler can measure the type for.
    let (mut measuring, palette) = with_measuring_palette();
    let measured = open(&mut measuring, "type.vectorcraft", &type_file());
    let canceled = CancelToken::new();
    canceled.cancel();
    let click = json!({"palette": palette, "event": "click", "control": 1});
    let reply = cancel::scope(&canceled, None, || measuring.execute("script.palette.event", &click)).unwrap();
    assert_eq!(reply["waiting"], true, "{reply}");
    assert!(!measuring.script_palette_can_start(), "the handler would read type laid out without its font");
    assert!(!db.installed_fonts_ready(), "nothing waited for the scan");

    // Writing the document out waits until the scan ends, which is let go once it waits.
    let written = AtomicBool::new(false);
    let folder = vectorcraft_testkit::TempDir::new("first-open-settled");
    let waited = std::thread::scope(|threads| {
        // Let go when a check here fails too, so that no thread waits on.
        let held = held;
        for (what, settle) in settled_by_the_installed_fonts(&folder) {
            let loading = Arc::new(AtomicBool::new(false));
            let window = FontWait::default().not_waiting().noting(loading.clone());
            let thread = threads.spawn(move || window.run(settle));
            wait_until(what, || loading.load(Ordering::Acquire) || thread.is_finished());
            assert!(loading.load(Ordering::Acquire), "{what} did not wait for the scan");
        }
        // Work that is canceled meanwhile stops waiting, without a change to its document.
        let (asked, token) = (Arc::new(AtomicBool::new(false)), CancelToken::new());
        let window = FontWait::default().not_waiting().noting(asked.clone());
        let canceled = threads.spawn({
            let token = token.clone();
            move || {
                window.run(|| {
                    let mut s = Session::new();
                    let uid = open(&mut s, "canceled.vectorcraft", &type_file());
                    let commands = [("document.serialize", json!({"format": "svg"})), ("layer.new", json!({}))];
                    let ends = cancel::scope(&token, None, || {
                        commands.map(|(id, params)| s.execute(id, &params).map_err(|e| matches!(e, EngineError::Cancelled)).map(drop))
                    });
                    (ends, document(&s, uid).is_dirty())
                })
            }
        });
        wait_until("the canceled write", || asked.load(Ordering::Acquire) || canceled.is_finished());
        assert!(asked.load(Ordering::Acquire), "the write did not wait for the scan");
        token.cancel();
        wait_until("the canceled commands to end", || canceled.is_finished());
        assert_eq!(canceled.join().unwrap(), ([Err(true); 2], false));
        assert!(!db.installed_fonts_ready());
        let release = threads.spawn(|| {
            wait_until("the write", || loading.load(Ordering::Acquire) || written.load(Ordering::Acquire));
            let waited = !written.load(Ordering::Acquire);
            drop(held);
            waited
        });
        let result = s.execute("document.serialize", &json!({"format": "svg"}));
        written.store(true, Ordering::Release);
        result.unwrap();
        release.join().unwrap()
    });
    assert!(waited, "the file was written before the installed fonts were there");

    assert!(!s.awaits_fonts() && s.documents().iter().all(|st| st.uid != closed));
    assert!(width(&text(&s, native)) > stood_in, "the installed font is wider than the one that stood in");
    for uid in [native, freehand] {
        let st = document(&s, uid);
        assert!(!st.is_dirty() && st.history.undo.is_empty(), "laying type out again is no edit");
        assert!(st.doc.unresolved_fonts.is_empty());
        let t = text(&s, uid);
        assert_eq!(t.cached_bounds, Some(vectorcraft_text::layout(db, &t).bounds));
    }
    for (uid, revision, edits, content) in before {
        let st = document(&s, uid);
        assert_eq!(st.revision == revision, plain.contains(&uid), "only a document with type is drawn again");
        assert!(st.revision_but_for_type() == edits && st.has_content(&content), "laying type out again changed document {uid}");
    }

    // The click starts in the first frame after the scan, which has not laid the type out again yet.
    assert!(measuring.type_out_of_date() && measuring.script_palette_can_start());
    measuring.script_palette_start().expect("the click starts its run").unwrap();
    let report = script_report(&mut measuring);
    let read: f64 = report["log"][0].as_str().and_then(|width| width.parse().ok()).unwrap_or_else(|| panic!("{report}"));
    let laid_out = width(&text(&measuring, measured));
    assert!(laid_out > stood_in && (read - laid_out).abs() < 0.01, "the handler read {read}, and the type is {laid_out} wide");

    // The name reads as it does in a file opened after the scan.
    let after = open(&mut s, "after.fh8", &vectorcraft_freehand::synth::repeated_paragraph("Two lines", 1));
    assert_eq!(font(&text(&s, freehand)), font(&text(&s, after)));
    assert_eq!(font(&text(&s, after)).0, FAMILY);
}

/// What edits, saves, exports or prints type waits for the installed fonts; opening, closing,
/// selecting, reading and recovery copies do not.
#[test]
fn commands_that_edit_or_write_type_wait_for_the_installed_fonts() {
    for id in [
        "object.move",
        "text.setStyle",
        "document.save",
        "document.export",
        "document.serialize",
        "clipboard.importSvg",
        "cut.preview",
        "labelPrint.preview",
        "labelPrint.dryRun",
        "file.newProfiles.applyDefaults",
        "text.documentFonts",
        "text.missingFonts",
        "text.useDocumentFonts",
        "document.installFont",
        "document.removeInstalledFont",
        "type.retypeScan",
        "script.palette.event",
    ] {
        assert!(waits_for_fonts(id), "{id}");
    }
    for id in ["document.open", "file.new", "file.close", "file.recovery.save", "select.all", "document.info"] {
        assert!(!waits_for_fonts(id), "{id}");
    }
    // The window's own commands that write or copy out what depends on the fonts.
    for id in ["docInfo.save", "ui.cssProperties.copySelected", "ui.labelPrintDialog", "ui.labelPrintDryRun"] {
        assert!(vectorcraft_engine::writes_artwork(id), "{id}");
    }
}
