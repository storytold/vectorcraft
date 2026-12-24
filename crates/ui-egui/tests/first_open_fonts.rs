//! The app's frames while the first scan of the installed fonts is still running: files open and are
//! drawn, and the question about missing fonts waits until it is known which are. One test in a
//! binary of its own: it holds the scan, and there is one per process.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use craft::ui::shell::embed;
use egui::accesskit::Role;
use egui::{Pos2, RawInput, Rect, vec2};
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
use vectorcraft_engine::Session;
use vectorcraft_text::test_fonts::{hold_global_scan, named_copy};
use vectorcraft_text::{FontDb, FontWait};
use vectorcraft_ui_egui::{VectorcraftApp, opening, panels, ui_fonts};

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

    drop(held);
    db.wait_for_installed();
    assert!((0..4).any(|_| frame(&mut app, &ctx)), "the font that is missing is asked about");
    assert!(app.ui.pending_fonts.is_empty(), "the document whose font is installed is not");
    assert!(!preflight_waits(&mut app, &ctx));
    assert!(!app.session.awaits_fonts() && app.session.documents().iter().all(|st| !st.is_dirty()));
}
