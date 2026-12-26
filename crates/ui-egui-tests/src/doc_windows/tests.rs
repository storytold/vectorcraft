use egui::{Pos2, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::menus::enabled;

include!("../../../ui-egui/src/tests/support/doc_windows/tests.rs");

/// Turning the Application Frame off and on moves the main window over the screen and back. A document's window stays
/// where it is on the desktop.
#[test]
fn a_document_window_stays_put_while_the_application_frame_goes_and_comes_back() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(1);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    app.support_frame_off();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let (framed, covering) = (pos2(300.0, 200.0), pos2(0.0, 25.0));
    // The host's report of a pass: where the main window is, in the OS's points, and whether that is over the screen.
    // Returns where the document's window is, in the OS's points.
    let pass = |app: &mut VectorcraftApp, at: Pos2, over: bool| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
        // Measured before the pass, whose UI Scaling can be a new one.
        let main = screen.translate(at.to_vec2()) / ctx.zoom_factor();
        let viewports = std::iter::once((egui::ViewportId::ROOT, main_window(main))).collect();
        let mut raw = egui::RawInput { screen_rect: Some(screen), viewports, ..Default::default() };
        app.raw_input(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            app.follow_frame(ui.ctx(), false, over);
        });
        out.textures_delta.clear();
        app.ui.floating.first().map(|w| (w.place * ctx.zoom_factor()).translate(at.to_vec2()))
    };
    let place = pass(&mut app, framed, false);
    assert!(place.is_some());
    app.ui.application_frame = false;
    assert_eq!(pass(&mut app, framed, false), place);
    assert_eq!(pass(&mut app, covering, true), place, "the frame is off");
    // UI Scaling changes the points the places are given in, and moves nothing.
    for scaling in [2.0, 1.0] {
        ctx.set_zoom_factor(scaling);
        assert_eq!(pass(&mut app, covering, true), place, "in the frame that UI Scaling becomes {scaling}");
        assert_eq!(pass(&mut app, covering, true), place, "after it");
    }
    app.ui.application_frame = true;
    assert_eq!(pass(&mut app, framed, false), place, "the frame is back");
}

#[test]
fn the_arrange_items_are_enabled_as_the_documents_allow() {
    let ids = [
        "window.arrange.cascade",
        "window.arrange.tile",
        "window.arrange.floatInWindow",
        "window.arrange.floatAllInWindows",
        "window.arrange.consolidateAllWindows",
    ];
    let states = |app: &VectorcraftApp| ids.map(|id| enabled(app, id));
    let mut app = app_with(0);
    assert_eq!(states(&app), [false; 5], "no document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [false, false, true, true, false], "one tabbed document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "two tabbed documents");
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, true, true], "the current document floats, one is tabbed");
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, false, true], "every document floats");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "consolidated");
}
