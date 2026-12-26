use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft::ui::shell::embed::{self, CloseDecision};
use craft::ui::testing::Fixture;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

/// An app with one Letter document open.
fn app_with_a_document() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
    app.sync_views();
    app
}

/// The app's state can lie on the stack, once for each window a test makes, so a file that waits for
/// its profile question is kept behind a pointer, and a read file holds one document by value: the
/// copies it keeps to apply Color Settings' policies again lie on the heap.
#[test]
fn a_file_that_waits_for_its_question_adds_no_document_to_the_app_state() {
    use std::mem::{size_of, size_of_val};
    let app = app_with_a_document();
    assert_eq!(size_of_val(&app.pending_profile_open), size_of::<usize>(), "the waiting file lies in the app's state");
    let (file, document) = (size_of::<vectorcraft_engine::cmd::fileio::ReadFile>(), size_of::<vectorcraft_doc::Document>());
    assert!(file < 2 * document, "a read file of {file} bytes holds more than one document of {document} bytes");
}

/// The app's state is at most 96 KB. A debug build gives every window a test makes its own room on a
/// test thread's 2 MB stack, so a large part of the state is kept behind a pointer: what the canvas
/// keeps between frames, the renderer of the Flattener Preview panel, and in the session the
/// interaction a command set aside and the filter run that calls commands.
#[test]
fn the_app_state_stays_small_enough_for_the_stack() {
    let size = std::mem::size_of::<VectorcraftApp>();
    assert!(size <= 96 << 10, "the app's state is {size} bytes: box the large field that was added");
}

/// The smoke trial: a debug assert or a panic anywhere in the whole frame (the shell, the dock,
/// the canvas, the dialogs and the messages) shows only when the whole window runs, which no
/// component trial does.
#[test]
fn the_whole_window_shows_for_three_frames() {
    let app = Rc::new(RefCell::new(app_with_a_document()));
    let shown = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| shown.borrow_mut().ui(ui));
    crate::testing::install(fixture.ctx());
    let host = app.borrow().host.clone();
    fixture.room(egui::vec2(1440.0, 900.0)).host(host);
    for _ in 0..3 {
        app.borrow_mut().tick(fixture.ctx());
        fixture.frame(Vec::new());
    }
    let area = app.borrow().canvas.windows.area;
    assert!(area.is_some_and(|r| r.width() > 0.0 && r.height() > 0.0), "the document got no room in the window: {area:?}");
}

/// One frame in which the OS asks the root window to close: the app draws its pass, then the
/// close path of `embed::logic` asks it what to do. Gives the decision the app made, `None` when
/// the close path did not ask.
fn close_frame(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<CloseDecision> {
    let mut raw = egui::RawInput::default();
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    let mut decision = None;
    ctx.run_ui(raw, |ui| {
        app.ui(ui);
        embed::logic(ui.ctx(), || {
            let answer = app.close_decision();
            decision = Some(answer);
            answer
        });
    })
    .textures_delta
    .clear();
    decision
}

/// Whether the window's dialog host shows the Unsaved Changes question.
// PLAN: assumed shell-w15's `unsaved::close_all` opens `HostedUnsavedChangesDialog` itself on the window's host (the sheet's Tests row names it).
fn asks_about_unsaved(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.get::<HostedUnsavedChangesDialog>().is_some()))
}

/// The window's close asks about unsaved documents instead of closing the window: with a modified
/// document the window stays while the Unsaved Changes question shows; with nothing to ask it
/// closes.
#[test]
fn the_close_caption_asks_about_unsaved_documents() {
    let ctx = crate::testing::ui_context();
    let mut app = app_with_a_document();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    assert_eq!(close_frame(&mut app, &ctx), Some(CloseDecision::Hold));
    assert!(asks_about_unsaved(&app), "the close asks about the modified document");

    let ctx = crate::testing::ui_context();
    let mut app = app_with_a_document();
    assert_eq!(close_frame(&mut app, &ctx), Some(CloseDecision::Close));
    assert!(!asks_about_unsaved(&app), "nothing unsaved, nothing asked");
}

/// A color swatch fills its well to the corners: every opaque rectangle the well paints has square corners, so a
/// small sample shows its whole color.
#[test]
fn a_color_swatch_paints_a_square_well() {
    use craft::theme::Srgba;
    use craft::ui::choice::Swatch;
    use craft::ui::contract::Show as _;
    let mut well = egui::Rect::NOTHING;
    let mut out = crate::testing::ui_context().run_ui(Default::default(), |ui| {
        well = Swatch::new("Color", Srgba::rgb(0.2, 0.6, 0.4)).show(ui).response.rect;
    });
    out.textures_delta.clear();
    let fills: Vec<(egui::Rect, egui::CornerRadius)> = out
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.fill.a() == 255 && well.expand(1.0).contains_rect(rect.rect) => Some((rect.rect, rect.corner_radius)),
            _ => None,
        })
        .collect();
    assert!(!fills.is_empty(), "the well paints its color in {well:?}");
    let rounded: Vec<_> = fills.iter().filter(|(_, corners)| *corners != egui::CornerRadius::ZERO).collect();
    assert!(rounded.is_empty(), "the well's corners are square: {rounded:?}");
}

/// Floating panel groups and tool palettes take the palette frame, square with a small shadow, not the rounded frame
/// of a floating window.
#[test]
fn floating_groups_take_the_palette_frame() {
    use craft::ui::docking::FloatingGroupLook;
    use craft::ui::runtime::env::Env;
    let mut look = None;
    crate::testing::ui_context().run_ui(Default::default(), |ui| look = Some(Env::of(ui).get::<FloatingGroupLook>())).textures_delta.clear();
    assert_eq!(look, Some(FloatingGroupLook::Palette));
}
