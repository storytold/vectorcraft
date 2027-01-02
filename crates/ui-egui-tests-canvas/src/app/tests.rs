use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft::ui::shell::embed::{self, CloseDecision};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/app/tests.rs");

/// The app's state is at most 24 KB, and the saved preferences that were read are a few pointers. A debug
/// build gives every window a test makes its own room on a test thread's 2 MB stack, and a function that
/// makes or moves an app can keep several copies of it there, so the large parts of the state are kept
/// behind a pointer: the session, the interface's state and the models of the larger dialogs and panels.
#[test]
fn the_app_state_stays_small_enough_for_the_stack() {
    let size = std::mem::size_of::<VectorcraftApp>();
    assert!(size <= 24 << 10, "the app's state is {size} bytes: box its largest field");
    let size = std::mem::size_of::<vectorcraft_ui_egui::layout_migration::ReadPreferences>();
    assert!(size <= 64, "the preferences that were read are {size} bytes: box the large field");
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
