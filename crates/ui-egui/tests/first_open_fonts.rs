//! The app's frames while the first scan of the installed fonts is still running: files open and are
//! drawn, and the question about missing fonts waits until it is known which are. One test in a
//! binary of its own: it holds the scan, and there is one per process.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::ui::shell::embed;
use egui::accesskit::Role;
use egui::{Pos2, RawInput, Rect, vec2};
use serde_json::json;
use vectorcraft_doc::{CharStyle, Document, Node, NodeId, NodeKind, TextKind, TextObject};
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore as _, save_within};
use vectorcraft_engine::tools::{PointerEvent, PointerKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_text::test_fonts::{first_scan_started, hold_global_scan, named_copy};
use vectorcraft_text::{FontDb, FontWait};
use vectorcraft_ui_egui::{Services, VectorcraftApp, background, opening, panels, placing, recovery, ui_fonts};

const FAMILY: &str = "Late Scan Sans";
/// A family that no installed font has until the test adds it.
const LATER: &str = "Zz Later Sans";

/// A native file with one line of type in `family`.
fn type_file(family: &str) -> Vec<u8> {
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let t = TextObject::point((20.0, 60.0).into(), "Wide words", CharStyle { font_family: family.into(), ..Default::default() });
    let id = doc.alloc_id();
    doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    vectorcraft_format::save_file(&doc)
}

/// One frame of the whole app → whether its accessibility tree holds a dialog.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    let raw = RawInput { focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1100.0))), ..Default::default() };
    embed::before_input(ctx, |out| app.frame_input(out));
    let mut output = ctx.run_ui(raw, |ui| {
        app.tick(ui.ctx());
        app.ui(ui);
    });
    output.textures_delta.clear();
    output.platform_output.accesskit_update.is_some_and(|update| update.nodes.iter().any(|(_, node)| node.role() == Role::Dialog))
}

/// Whether the Production Preflight panel says it waits for the fonts.
fn preflight_waits(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    says_fonts_load(app, ctx, panels::preflight::show)
}

/// Whether the panel that `show` draws says "Loading fonts…".
fn says_fonts_load(app: &mut VectorcraftApp, ctx: &egui::Context, show: fn(&mut VectorcraftApp, &mut egui::Ui)) -> bool {
    let raw = RawInput { focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 800.0))), ..Default::default() };
    let mut output = ctx.run_ui(raw, |ui| show(app, ui));
    output.textures_delta.clear();
    let update = output.platform_output.accesskit_update.expect("accessibility is on");
    update.nodes.iter().any(|(_, node)| [node.label(), node.value()].into_iter().flatten().any(|text| text.contains("Loading fonts…")))
}

/// Open the file `bytes` as File › Open does, on a thread of its own.
fn open(app: &mut VectorcraftApp, path: &str, bytes: Vec<u8>) {
    let open = app.session.documents().len();
    opening::start(app, path, bytes);
    vectorcraft_testkit::wait_until(path, || {
        opening::poll(app);
        app.session.documents().len() > open || !opening::any_shown(app)
    });
    assert!(app.session.documents().len() > open, "{path} did not open: {}", app.ui.status);
}

/// An app with two modified documents, one without type and one with type in [`FAMILY`], and the
/// store of its recovery copies.
fn with_modified_documents() -> (VectorcraftApp, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::default());
    let services = Services { recovery_store: Some(store.clone()), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.prefs.autosave_interval = 2;
    app.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let typed = json!({"name": "typed.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&type_file(FAMILY))});
    app.session.execute("document.open", &typed).unwrap();
    for uid in app.session.documents().iter().map(|st| st.uid).collect::<Vec<_>>() {
        let st = app.session.document_mut(uid).unwrap();
        Arc::make_mut(&mut st.doc).metadata.modified = Some(1);
    }
    (app, store)
}

/// The height of the frame of area type `id` in `doc`.
fn frame_height(doc: &Document, id: NodeId) -> f64 {
    let Some(NodeKind::Text(text)) = doc.node(id).map(|node| &node.kind) else { panic!("no type object {id:?}") };
    let TextKind::Area { frame } = &text.kind else { panic!("{id:?} is not area type") };
    frame.bounds().expect("a frame").height()
}

/// How many recovery copies `store` holds.
fn copies(store: &MemoryStore) -> usize {
    store.list().unwrap().iter().filter(|name| name.ends_with(".vectorcraft")).count()
}

#[test]
fn files_show_during_the_font_scan_and_missing_fonts_are_asked_about_after_it() {
    let dir = vectorcraft_testkit::TempDir::new("first-open-frames");
    std::fs::write(dir.join("Late.ttf"), named_copy(true, (FAMILY, "Regular", "Version 1.000", "LateScanSans-Regular")).unwrap()).unwrap();
    let held = hold_global_scan(vec![dir.to_path_buf()]).expect("no font has been looked up yet");
    let db = FontDb::global();
    let _window = FontWait::default().not_waiting().enter();
    let ctx = egui::Context::default();
    embed::install(&ctx, craft::ui::testing::install_spec(), &ui_fonts()).unwrap();
    ctx.enable_accesskit();
    let (requests, received) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(received);
    assert!(!first_scan_started(db), "an app that draws no frame and looks up no font scans no fonts");
    drop(VectorcraftApp::boxed(Session::new(), Default::default()));
    assert!(first_scan_started(db), "the desktop and web programs start the scan before their first frame");
    frame(&mut app, &ctx);

    open(&mut app, "/art/installed.vectorcraft", type_file(FAMILY));
    open(&mut app, "/art/missing.vectorcraft", type_file("Zz Missing Family"));
    for _ in 0..4 {
        assert!(!frame(&mut app, &ctx), "a font still being looked for is not missing");
    }
    assert!(preflight_waits(&mut app, &ctx), "no font is reported missing yet");
    for category in ["fonts", "fontDetails"] {
        app.run("ui.docInfo.category", json!({ "category": category })).unwrap();
        assert!(says_fonts_load(&mut app, &ctx, panels::doc_info::show), "{category}: nor in Document Info");
    }
    // An automation request can cancel a file that waits for the fonts too, while one that reads the
    // document waits for them.
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><text y="20" font-family="Late Scan Sans">Type</text></svg>"#;
    for command in ["file.cancelOpen", "file.cancelPlace"] {
        if command == "file.cancelOpen" {
            opening::start(&mut app, "/art/waits.svg", svg.as_bytes().to_vec());
        } else {
            placing::start(&mut app, &json!({"name": "waits.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())}), false).unwrap();
            assert!(placing::can_cancel(&app));
        }
        let (cancel, canceled) = craft::automation::ControlRequest::new("engine.execute", json!({"command": command}));
        requests.send(cancel).unwrap();
        let reply = (0..10).find_map(|_| {
            frame(&mut app, &ctx);
            canceled.try_recv().ok()
        });
        assert_eq!(reply.map(|reply| reply["result"]["cancelled"].clone()), Some(json!(1)), "{command}");
        assert!(!opening::any_shown(&app));
        assert!(!placing::can_cancel(&app));
    }
    // A canceled Place that waits for the fonts keeps no later one waiting.
    let mut placer = VectorcraftApp::new(Session::new(), Default::default());
    placer.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    placing::start(&mut placer, &json!({"name": "waits.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())}), false).unwrap();
    vectorcraft_testkit::wait_until("Place waits for the font scan", || placing::waiting_for_fonts(&placer));
    assert_eq!(placing::cancel_all(&mut placer)["cancelled"], json!(1));
    assert!(!placer.session.doc().unwrap().is_dirty());
    let plain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="20" height="20" fill="#f00"/></svg>"##;
    placing::start(&mut placer, &json!({"name": "plain.svg", "dataBase64": vectorcraft_format::base64_encode(plain)}), false).unwrap();
    vectorcraft_testkit::wait_until("the picture without type", || {
        placing::poll(&mut placer);
        !placing::can_cancel(&placer)
    });
    assert!(placer.session.doc().unwrap().is_dirty(), "nothing was placed: {}", placer.ui.status);
    let (inspect, inspected) = craft::automation::ControlRequest::new("document.inspect", json!({}));
    requests.send(inspect).unwrap();
    for _ in 0..4 {
        frame(&mut app, &ctx);
    }
    assert!(inspected.try_recv().is_err(), "the inspection waits for the fonts");
    assert!(!db.installed_fonts_ready(), "a frame waited for the scan");
    assert_eq!(app.ui.pending_fonts.len(), 2, "both documents are looked at when the scan ends");
    assert!(app.session.awaits_fonts());

    // Data Recovery copies the documents without type now, and one with type after the scan.
    let (mut edited, store) = with_modified_documents();
    recovery::tick(&mut edited, 0.0);
    assert_eq!(recovery::tick(&mut edited, 120.0), 1, "only the document with type waits");
    assert_eq!(copies(&store), 1);
    recovery::frame(&mut edited, 121.0);
    assert_eq!(copies(&store), 1, "the document with type still waits");
    // A scan that takes longer than a round holds no copy back for more than one.
    let (mut stalled, late) = with_modified_documents();
    recovery::tick(&mut stalled, 0.0);
    assert_eq!(recovery::tick(&mut stalled, 120.0), 1);
    assert_eq!(recovery::tick(&mut stalled, 240.0), 1, "the document with type has waited a round");
    assert_eq!(copies(&late), 2);
    Arc::make_mut(&mut stalled.session.doc_mut().unwrap().doc).metadata.modified = Some(2);
    assert_eq!(recovery::tick(&mut stalled, 360.0), 1, "nor does it wait again once it has changed");
    // Its copy, found gone, is written again without waiting.
    let gone: Vec<String> = late.list().unwrap().into_iter().filter(|name| name.ends_with(".vectorcraft") || name.ends_with(".json")).collect();
    gone.iter().for_each(|name| late.remove(name).unwrap());
    recovery::frame(&mut stalled, 420.0);
    assert_eq!(copies(&late), 2, "both copies are back");
    // One being written when it is due without the fonts is copied as soon as that write ends.
    let (mut writing, soon) = with_modified_documents();
    recovery::tick(&mut writing, 0.0);
    assert_eq!(recovery::tick(&mut writing, 120.0), 1);
    let typed = writing.session.doc().unwrap().uid;
    let (release, wait) = std::sync::mpsc::channel();
    let work = move |_: background::Writer| wait.recv().map_err(|e| e.to_string());
    writing.services.write_shared = Some(Arc::new(|_: &str, _: &[u8]| Ok(())));
    background::run(&mut writing, true, String::new(), Some(typed), work, |_, r| r).unwrap();
    writing.services.write_shared = None;
    recovery::frame(&mut writing, 240.0);
    assert_eq!(copies(&soon), 1, "the document with type is still being written");
    release.send(json!(null)).unwrap();
    background::wait_all(&mut writing);
    recovery::frame(&mut writing, 241.0);
    assert_eq!(copies(&soon), 2, "it waits for the fonts or the next round again");
    // An app that closes now copies both: there is no later round.
    let (mut closing, left) = with_modified_documents();
    Arc::make_mut(&mut closing.session.doc_mut().unwrap().doc).unresolved_fonts = [(FAMILY.into(), "Regular".into())].into();
    save_within(&mut closing.session, std::time::Duration::from_secs(120)).unwrap();
    assert_eq!(copies(&left), 2);
    let listed = |name: &String| name.ends_with(".json") && String::from_utf8_lossy(&left.read(name).unwrap()).contains("unresolved_fonts");
    assert_eq!(left.list().unwrap().iter().filter(|name| listed(name)).count(), 1, "the names still to be looked up go with the copy");
    // So does one whose window loses its graphics.
    let (mut unseen, kept) = with_modified_documents();
    assert!(unseen.graphics_lost("test"), "every modified document has a copy");
    assert_eq!(copies(&kept), 2);
    let marked = |name: &String| name.ends_with(".json") && String::from_utf8_lossy(&kept.read(name).unwrap()).contains("before_installed_fonts");
    assert_eq!(kept.list().unwrap().iter().filter(|name| marked(name)).count(), 1, "the copy with type is laid out again when it is restored");
    assert!(!db.installed_fonts_ready(), "a recovery copy waited for the scan");

    drop(held);
    db.wait_for_installed();
    assert!(app.session.type_out_of_date(), "the catalog can finish between the frame's font poll and Preflight drawing");
    assert!(preflight_waits(&mut app, &ctx), "Preflight keeps waiting for the active document to reflow");
    assert!(!craft::ui::runtime::frame::take_output(&ctx).announcements.iter().any(|text| text == "Preflight results updated."));
    edited.session.poll_fonts();
    recovery::frame(&mut edited, 122.0);
    assert_eq!(copies(&store), 2, "the document with type is copied before the next round");
    assert!(!says_fonts_load(&mut app, &ctx, panels::doc_info::show), "Document Info says which fonts are missing");
    let announcements = craft::ui::runtime::frame::take_output(&ctx).announcements;
    assert_eq!(announcements.iter().filter(|text| text.as_str() == "Font information updated.").count(), 1);
    assert!(!says_fonts_load(&mut app, &ctx, panels::doc_info::show));
    assert!(!craft::ui::runtime::frame::take_output(&ctx).announcements.iter().any(|text| text == "Font information updated."));
    assert!((0..4).any(|_| frame(&mut app, &ctx)), "the font that is missing is asked about");
    assert!(app.ui.pending_fonts.is_empty(), "the document whose font is installed is not");
    assert!(!preflight_waits(&mut app, &ctx));
    let announcements = craft::ui::runtime::frame::take_output(&ctx).announcements;
    assert_eq!(announcements.iter().filter(|text| text.as_str() == "Preflight results updated.").count(), 1);
    assert!(!preflight_waits(&mut app, &ctx));
    assert!(!craft::ui::runtime::frame::take_output(&ctx).announcements.iter().any(|text| text == "Preflight results updated."));
    let inspection = (0..10).find_map(|_| {
        frame(&mut app, &ctx);
        inspected.try_recv().ok()
    });
    assert!(inspection.is_some_and(|reply| reply["result"]["layers"].is_array()), "the inspection is answered after the scan");
    assert!(!app.session.awaits_fonts() && app.session.documents().iter().all(|st| !st.is_dirty()));

    // Export As, while the Dimension tool waits for its second point, writes type laid out in a font
    // that arrived after the first one. The tool and the open document go on as they were.
    let written = Rc::new(RefCell::new(vec![]));
    let file = written.clone();
    let write = move |_: &str, bytes: &[u8]| {
        *file.borrow_mut() = bytes.to_vec();
        Ok::<(), String>(())
    };
    let mut drawing = VectorcraftApp::new(Session::new(), Services { write: Some(Box::new(write)), ..Default::default() });
    drawing.run("file.new", json!({"width": 600, "height": 600})).unwrap();
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let story = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "font": LATER, "size": 13, "area": area});
    let id = NodeId(drawing.run("text.create", story).unwrap()["id"].as_u64().unwrap());
    let view = ViewInfo::default();
    drawing.session.select_tool("dimension", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        drawing.session.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
    }
    let shown = drawing.session.doc().unwrap().doc.clone();
    db.add_font(named_copy(true, (LATER, "Regular", "Version 1.000", "LaterSans-Regular")).unwrap());
    Session::new().execute("text.rescanFonts", &json!({})).unwrap();
    drawing.run("file.exportAs", json!({"path": "/out/type.vectorcraft"})).unwrap();
    assert!(drawing.session.tool_busy(), "the first point still waits for the second");
    assert!(Arc::ptr_eq(&drawing.session.doc().unwrap().doc, &shown), "the open document was replaced");
    drawing.session.select_tool("selection", view).unwrap();
    drawing.session.poll_fonts();
    let in_the_font = frame_height(&drawing.session.doc().unwrap().doc, id);
    assert_ne!(frame_height(&shown, id), in_the_font, "the font sets the story in a frame of another height");
    assert_eq!(frame_height(&vectorcraft_format::load(&written.borrow()).unwrap(), id), in_the_font, "the file has the fallback's frame");
}
