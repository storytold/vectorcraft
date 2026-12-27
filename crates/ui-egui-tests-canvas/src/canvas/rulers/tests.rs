#![allow(clippy::unwrap_used)]

use craft::behavior::{Axis, GesturePhase};
use craft::ui::canvas::GuideDrag;
use serde_json::json;
use vectorcraft_engine::Session;

use super::guide;
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/canvas/rulers/tests.rs");

fn drag(along: Axis, phase: GesturePhase, at: f64, cmd: bool) -> GuideDrag {
    GuideDrag::new_guide(along, phase, Some(at), craft::keymap::Mods { cmd, ..Default::default() })
}

/// One pass of the strip's guide.
fn send(app: &mut VectorcraftApp, ctx: &egui::Context, drag: GuideDrag) {
    ctx.run_ui(Default::default(), |ui| guide(app, ui, &drag)).textures_delta.clear();
}

fn guides(app: &VectorcraftApp) -> Vec<(bool, f64)> {
    app.session.active().unwrap().doc.ruler_guides().iter().map(|g| (g.vertical, g.pos)).collect()
}

#[test]
fn new_ruler_guides_follow_alt_through_preview_release_and_undo() {
    for along in [Axis::X, Axis::Y] {
        let (mut app, ctx) = (app(), crate::testing::ui_context());
        let (before, undo) = (app.session.active().unwrap().doc.clone(), undo_len(&app));
        let vertical = matches!(along, Axis::Y);
        send(&mut app, &ctx, drag(along, GesturePhase::Begin, 80.0, false));
        send(&mut app, &ctx, drag(along, GesturePhase::Update, 120.0, false));
        assert_eq!(guides(&app), [(vertical, 120.0)], "the guide previews");
        assert_eq!(undo_len(&app), undo, "a preview is no undo step");
        send(&mut app, &ctx, drag(along, GesturePhase::Commit, 147.0, false));
        assert_eq!(guides(&app), [(vertical, 147.0)]);
        let st = app.session.active().unwrap();
        assert_eq!((st.history.undo.len(), st.history.undo.last().unwrap().label.as_str()), (undo + 1, "New Guide"));
        app.session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(&*app.session.active().unwrap().doc, &*before);
    }
}

#[test]
fn new_ruler_guide_alt_cancel_keeps_document_and_redo() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.session.execute("shape.rectangle", &json!({"x": 40, "y": 50, "width": 20, "height": 30})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let history = |app: &VectorcraftApp| (undo_len(app), app.session.active().unwrap().history.redo.len());
    let before_history = history(&app);
    assert_eq!(before_history.1, 1);
    send(&mut app, &ctx, drag(Axis::X, GesturePhase::Begin, 80.0, false));
    send(&mut app, &ctx, drag(Axis::X, GesturePhase::Update, 120.0, false));
    assert_eq!(guides(&app).len(), 1);
    send(&mut app, &ctx, GuideDrag::new_guide(Axis::X, GesturePhase::Cancel, None, Default::default()));
    assert_eq!(&*app.session.active().unwrap().doc, &*before);
    assert_eq!(history(&app), before_history);
}

/// Cmd on the drag's first event makes an artboard guide with the preference on, a canvas guide with it off; a guide
/// beyond the artboard is not made with it on.
#[test]
fn cmd_ruler_drags_make_artboard_guides_with_the_preference_on() {
    for on in [false, true] {
        let (mut app, ctx) = (app(), crate::testing::ui_context());
        app.session.execute("prefs.set", &json!({"key": "cmdRulerDragArtboardGuides", "value": on})).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].id;
        let place = |app: &mut VectorcraftApp, at: f64| {
            send(app, &ctx, drag(Axis::Y, GesturePhase::Begin, at, true));
            send(app, &ctx, drag(Axis::Y, GesturePhase::Commit, at, false));
        };
        place(&mut app, 80.0);
        let made = app.session.active().unwrap().doc.ruler_guides();
        assert_eq!((made.len(), made[0].artboard), (1, on.then_some(board)), "on {on}");
        place(&mut app, 500.0);
        assert_eq!(guides(&app).len(), if on { 1 } else { 2 }, "on {on}");
    }
}

#[test]
fn guides_from_the_rulers_snap_and_artboard_guides_span_their_artboard() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.ui.view.smart_guides = true;
    app.ui.view.snap_to_point = true;
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 300})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    for (along, near) in [(Axis::Y, 203.0), (Axis::X, 297.0)] {
        send(&mut app, &ctx, drag(along, GesturePhase::Begin, near, false));
        send(&mut app, &ctx, drag(along, GesturePhase::Commit, near, false));
    }
    assert_eq!(guides(&app), [(true, 200.0), (false, 300.0)], "onto the side's midpoint and the artboard's edge");
    app.select_tool("artboard");
    let board = app.session.active().unwrap().doc.artboards[0].id;
    send(&mut app, &ctx, drag(Axis::X, GesturePhase::Begin, 50.0, false));
    send(&mut app, &ctx, drag(Axis::X, GesturePhase::Commit, 50.0, false));
    assert_eq!(app.session.active().unwrap().doc.ruler_guides().last().unwrap().artboard, Some(board));
}

/// A guide being dragged shows its position readout.
#[test]
fn ruler_guide_origin_tooltip_matches_selected_guide_fields() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Begin, 80.0, false));
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Update, 120.0, false));
    let overlays = app.session.overlays(app.view_info());
    assert!(overlays.iter().any(|o| format!("{o:?}").starts_with("Measure")), "{overlays:?}");
}

#[test]
fn trim_view_makes_no_guide_from_the_rulers() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.ui.view.trim_view = true;
    let undo = undo_len(&app);
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Begin, 80.0, false));
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Update, 100.0, false));
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Commit, 120.0, false));
    // A strip's double press.
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Commit, 150.0, false));
    assert!(guides(&app).is_empty() && !app.session.ruler_guide_dragging());
    assert_eq!(undo_len(&app), undo);
}

#[test]
fn a_ruler_drag_trim_view_cancelled_stays_cancelled_until_released() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.ui.view.trim_view = true;
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Begin, 80.0, false));
    app.ui.view.trim_view = false;
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Update, 100.0, false));
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Commit, 120.0, false));
    assert!(guides(&app).is_empty());
    // The next drag is free again.
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Begin, 80.0, false));
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Commit, 120.0, false));
    assert_eq!(guides(&app), [(true, 120.0)]);
}

/// A strip's double press reports one `Commit` with no `Begin`: one guide at the pointer, even with guides hidden.
#[test]
fn double_clicking_a_ruler_adds_a_guide_at_that_position() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.ui.view.guides = false;
    let undo = undo_len(&app);
    send(&mut app, &ctx, drag(Axis::Y, GesturePhase::Commit, 150.0, false));
    assert_eq!(guides(&app), [(true, 150.0)]);
    assert!(app.ui.view.guides, "the new guide shows");
    assert_eq!(undo_len(&app), undo + 1);
}

/// The top and left strips' thickness under the app's root values, and under them with `strip` instead.
fn strips(strip: Option<craft::ui::canvas::RulerStrip>) -> (f32, f32) {
    use std::cell::Cell;
    use std::rc::Rc;

    let seen = Rc::new(Cell::new((0.0, 0.0)));
    let shown = Rc::clone(&seen);
    let mut fx = craft::ui::testing::Fixture::new(move |ui| {
        let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 300.0));
        let (top, left, _) = craft::ui::canvas::Rulers::strips(ui, full);
        shown.set((top.height(), left.width()));
    });
    let mut root = crate::app::root_env(&vectorcraft_engine::Prefs::default(), 1.0, None);
    if let Some(strip) = strip {
        root.values.set(strip);
    }
    fx.root(root).settle();
    seen.get()
}

/// The canvas's rulers are the slim strips: thinner than the tall ones that leave room for markers, and as thick along
/// the top as down the left.
#[test]
fn the_canvas_rulers_are_slim_strips() {
    let (top, left) = strips(None);
    let (tall_top, tall_left) = strips(Some(craft::ui::canvas::RulerStrip::Tall));
    assert!(top > 0.0 && top < tall_top, "the top strip is thinner than a tall one: {top} against {tall_top}");
    assert!(left < tall_left, "the left strip is thinner than a tall one: {left} against {tall_left}");
    assert!((top - left).abs() < 0.5, "both strips are one thickness: {top} and {left}");
}
