//! The app's frames while the first scan of the installed fonts is still running: files open and are
//! drawn, and the question about missing fonts waits until it is known which are. One test in a
//! binary of its own: it holds the scan, and there is one per process.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use craft::ui::shell::embed;
use egui::accesskit::Role;
use egui::{Pos2, RawInput, Rect, vec2};
use serde_json::json;
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore as _, save_within};
use vectorcraft_text::test_fonts::{hold_global_scan, named_copy};
use vectorcraft_text::{FontDb, FontWait};
use vectorcraft_ui_egui::{Services, VectorcraftApp, opening, panels, recovery, ui_fonts};

const FAMILY: &str = "Late Scan Sans";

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
    let raw = RawInput { focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 800.0))), ..Default::default() };
    let mut output = ctx.run_ui(raw, |ui| panels::preflight::show(app, ui));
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
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    frame(&mut app, &ctx);

    open(&mut app, "/art/installed.vectorcraft", type_file(FAMILY));
    open(&mut app, "/art/missing.vectorcraft", type_file("Zz Missing Family"));
    for _ in 0..4 {
        assert!(!frame(&mut app, &ctx), "a font still being looked for is not missing");
    }
    assert!(preflight_waits(&mut app, &ctx), "no font is reported missing yet");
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
    // An app that closes now copies both: there is no later round.
    let (mut closing, left) = with_modified_documents();
    Arc::make_mut(&mut closing.session.doc_mut().unwrap().doc).unresolved_fonts = vec![(FAMILY.into(), "Regular".into())];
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
    edited.session.poll_fonts();
    recovery::frame(&mut edited, 122.0);
    assert_eq!(copies(&store), 2, "the document with type is copied before the next round");
    assert!((0..4).any(|_| frame(&mut app, &ctx)), "the font that is missing is asked about");
    assert!(app.ui.pending_fonts.is_empty(), "the document whose font is installed is not");
    assert!(!preflight_waits(&mut app, &ctx));
    assert!(!app.session.awaits_fonts() && app.session.documents().iter().all(|st| !st.is_dirty()));
}
