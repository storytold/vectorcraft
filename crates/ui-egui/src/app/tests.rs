use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft::ui::shell::embed::{self, CloseDecision};
use craft::ui::testing::Fixture;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

#[test]
fn successive_input_filters_report_receipt_slots_in_original_order() {
    let mut original_slots = vec![0, 1, 2, 3];
    let mut receipts = vec![Some(10), Some(11), Some(12), Some(13)];

    // The capture filter removes a non-key event at slot 1.
    let removed_by_capture = super::remap_removed_event_indices(&mut original_slots, &[1]);
    assert_eq!(removed_by_capture, [1]);

    // The next filter sees compacted slot 1, which is original slot 2.
    let removed_by_layout_text = super::remap_removed_event_indices(&mut original_slots, &[1]);
    assert_eq!(removed_by_layout_text, [2]);
    let mut removed = removed_by_capture;
    removed.extend(removed_by_layout_text);
    removed.sort_unstable();
    for index in removed.into_iter().rev() {
        receipts.remove(index);
    }

    assert_eq!(receipts, [Some(10), Some(13)], "later surviving events retain their own receipts");
    assert_eq!(original_slots, [0, 3], "remaining event order is unchanged");
}

/// An app with one Letter document open.
fn app_with_a_document() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
    app.sync_views();
    app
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
