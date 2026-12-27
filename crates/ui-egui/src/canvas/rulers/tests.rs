#![allow(clippy::unwrap_used)]

use craft::behavior::{Axis, CanvasView, GesturePhase, Mixed};
use craft::ui::canvas::{Canvas, GuideDrag};
use craft::ui::contract::ShowContainer;
use craft::ui::runtime::env::Env;
use craft::ui::testing::{Fixture, pointer};
use craft_geom::Point;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

use super::{BodyKind, apply, guide, scales, snap_zero, unit_of, units, zero_begin, zero_cancel, zero_commit, zero_update};
use crate::VectorcraftApp;

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.rulers = true;
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app
}

fn drag(along: Axis, phase: GesturePhase, at: f64, cmd: bool) -> GuideDrag {
    GuideDrag::new_guide(along, phase, Some(at), craft::keymap::Mods { cmd, ..Default::default() })
}

/// One pass of the strip's guide.
fn send(app: &mut VectorcraftApp, ctx: &egui::Context, drag: GuideDrag) {
    ctx.run_ui(Default::default(), |ui| guide(app, ui, &drag)).textures_delta.clear();
}

/// One pass of the zero-point gesture.
fn zero(app: &mut VectorcraftApp, ctx: &egui::Context, step: impl Fn(&mut VectorcraftApp, &egui::Ui)) {
    ctx.run_ui(Default::default(), |ui| step(app, ui)).textures_delta.clear();
}

fn guides(app: &VectorcraftApp) -> Vec<(bool, f64)> {
    app.session.active().unwrap().doc.ruler_guides().iter().map(|g| (g.vertical, g.pos)).collect()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

#[test]
fn the_ruler_menu_lists_each_document_unit_in_order() {
    assert!(units().iter().copied().map(unit_of).eq(Unit::ALL.into_iter().map(Some)));
}

#[test]
fn the_ruler_menu_distinguishes_feet_and_inches_from_feet() {
    let mut app = app();
    app.run("document.setUnits", json!({"units": "Feet & Inches"})).unwrap();
    let app = Rc::new(RefCell::new(app));
    let shown_app = Rc::clone(&app);
    let menu_pos = Rc::new(Cell::new(egui::Pos2::ZERO));
    let shown_pos = Rc::clone(&menu_pos);
    let mut fixture = Fixture::new(move |ui| {
        let mut app = shown_app.borrow_mut();
        let rect = ui.available_rect_before_wrap();
        shown_pos.set(egui::pos2(rect.center().x, rect.min.y + 4.0));
        let view = CanvasView::new(rect, Point::new(f64::from(rect.center().x), f64::from(rect.center().y)), 1.0);
        let (x, y, zero) = scales(&app);
        let shown = Canvas::new("Document").view(view).rulers(x, y).with_rulers(Some(super::strips(zero, BodyKind::Live))).show(ui, |_, _| {});
        if let Some(out) = shown.output.rulers {
            apply(&mut app, ui, &out, false);
        }
    });
    fixture.room(egui::vec2(500.0, 400.0)).settle();

    for (before, after) in [(Unit::FeetInches, Unit::Feet), (Unit::Feet, Unit::FeetInches)] {
        let at = menu_pos.get();
        fixture.frame(vec![pointer::moved(at)]);
        fixture.frame(vec![pointer::secondary(at, true)]);
        fixture.frame(vec![pointer::secondary(at, false)]);
        fixture.settle();
        let current = fixture.by_label(before.label()).unwrap_or_else(|| panic!("the menu lists {}", before.label()));
        let next = fixture.by_label(after.label()).unwrap_or_else(|| panic!("the menu lists {}", after.label()));
        assert_eq!(fixture.tree().toggled_of(current.node), Some(Mixed::Same(true)));
        assert_ne!(fixture.tree().toggled_of(next.node), Some(Mixed::Same(true)));
        fixture.click(&next).settle();
        assert_eq!(app.borrow().session.general_unit(), after);
    }
}

/// Video Rulers at aspect 0.9 count a 720-wide artboard 800 pixels across and the height a pixel a point; off, the
/// General unit from the ruler origin.
#[test]
fn video_rulers_count_the_artboard_in_pixels_of_its_aspect_ratio() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 720, "height": 480})).unwrap();
    app.session.execute("artboard.setProps", &json!({"index": 0, "videoRulerPixelAspectRatio": 0.9})).unwrap();
    app.session.execute("document.setRulerOrigin", &json!({"x": 10, "y": 20, "artboard": 0})).unwrap();
    app.ui.view.video_rulers = true;
    let r = app.session.active().unwrap().doc.artboards[0].rect;
    let (x, y, zero) = scales(&app);
    assert_eq!(zero, Point::new(r.x0, r.y0));
    assert!((x.units.distance(r.x1, zero.x) - 800.0).abs() < 1e-9);
    assert!((y.units.distance(r.y1, zero.y) - 480.0).abs() < 1e-9);
    assert!((x.units.distance(r.x0 + 9.0, zero.x) - 10.0).abs() < 1e-9, "a pixel is 0.9 pt wide");
    app.ui.view.video_rulers = false;
    let (x, _, zero) = scales(&app);
    assert_eq!(zero, Point::new(10.0, 20.0));
    assert!((x.units.distance(110.0, zero.x) - 100.0).abs() < 1e-9, "points from the ruler origin");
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

/// A canvas at 100% that shows the artboard and 900 points to the right of it.
fn wide_view() -> CanvasView {
    CanvasView::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2000.0, 800.0)), Point::new(300.0, 150.0), 1.0)
}

/// The dragged zero point snaps to the art the canvas shows in this pass, also where the app's view, which takes the
/// canvas's after the pass, does not show it yet. Art that comes into view during the drag is a target from then on,
/// and art that leaves it no longer is.
#[test]
fn a_ruler_origin_drag_snaps_to_art_the_canvas_shows_for_the_first_time() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.ui.view.smart_guides = true;
    app.session.execute("shape.rectangle", &json!({"x": 700, "y": 110, "width": 100, "height": 100})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let narrow = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
    let view = app.view_mut().unwrap();
    view.rect = narrow;
    (view.zoom, view.center) = (1.0, Point::new(200.0, 150.0));
    let narrow = CanvasView::new(narrow, Point::new(200.0, 150.0), 1.0);
    // Near the line of the rectangle's top edge, away from every edge and center of the artboard.
    let (at, line) = (Point::new(300.0, 111.5), Point::new(300.0, 110.0));
    zero(&mut app, &ctx, zero_begin);
    for (view, want) in [(narrow, at), (wide_view(), line), (narrow, at)] {
        zero(&mut app, &ctx, |app, ui| {
            let to = snap_zero(app, ui.ctx(), at, &view);
            assert!(to.distance(want) < 1e-4, "{to:?} {want:?}");
        });
    }
}

/// A zero-point drag edits nothing until the release, which is one history step.
#[test]
fn ruler_guide_shift_origin_preview_release_and_history() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    let (before, undo) = (app.session.active().unwrap().doc.clone(), undo_len(&app));
    let to = Point::new(125.25, 90.5);
    zero(&mut app, &ctx, zero_begin);
    zero(&mut app, &ctx, |app, ui| {
        assert!(snap_zero(app, ui.ctx(), to, &wide_view()).distance(to) < 1e-4, "nothing to snap to");
        zero_update(app, ui);
    });
    assert_eq!(&*app.session.active().unwrap().doc, &*before, "the preview does not edit");
    zero(&mut app, &ctx, |app, ui| zero_commit(app, ui, to));
    assert!(app.ruler_origin().distance(to) < 1e-4);
    assert_eq!(undo_len(&app), undo + 1);
}

#[test]
fn ruler_guide_shift_origin_cancel_preserves_redo() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    app.session.execute("shape.rectangle", &json!({"x": 40, "y": 50, "width": 20, "height": 30})).unwrap();
    app.session.execute("edit.undo", &json!({})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    zero(&mut app, &ctx, zero_begin);
    zero(&mut app, &ctx, |app, ui| {
        snap_zero(app, ui.ctx(), Point::new(50.0, 60.0), &wide_view());
        zero_update(app, ui);
    });
    zero(&mut app, &ctx, zero_cancel);
    assert_eq!(&*app.session.active().unwrap().doc, &*before);
    assert_eq!(app.session.active().unwrap().history.redo.len(), 1);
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

#[test]
fn trim_view_toggled_during_a_ruler_origin_drag_cancels_it() {
    let (mut app, ctx) = (app(), crate::testing::ui_context());
    let (before, undo) = (app.session.active().unwrap().doc.clone(), undo_len(&app));
    zero(&mut app, &ctx, zero_begin);
    app.ui.view.trim_view = true;
    zero(&mut app, &ctx, |app, ui| {
        assert_eq!(snap_zero(app, ui.ctx(), Point::new(50.0, 60.0), &wide_view()), Point::new(50.0, 60.0));
    });
    // Turned off again before the release, the drag stays cancelled.
    app.ui.view.trim_view = false;
    zero(&mut app, &ctx, |app, ui| zero_commit(app, ui, Point::new(50.0, 60.0)));
    assert_eq!(&*app.session.active().unwrap().doc, &*before);
    assert_eq!(undo_len(&app), undo);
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

/// The rulers write each labelled tick's signed position with the decimals its step needs and no trailing zeros, as
/// production did: an inch ruler's binary steps keep their exact value (1/16 is `0.0625`, not `0.06`, #2827), a
/// sixteenth-inch ruler labels the inch `1`, and a hair left of the zero point is `0`.
#[test]
fn ruler_labels_carry_the_sign_and_the_steps_decimals() {
    let mut app = app();
    app.run("document.setUnits", json!({"units": "Inches"})).unwrap();
    let (x, _, _) = scales(&app);
    let ctx = crate::testing::ui_context();
    let mut units = None;
    ctx.run_ui(Default::default(), |ui| units = Some(Env::of(ui).units())).textures_delta.clear();
    let units = units.unwrap();
    for (value, step, want) in [
        (100.0000001, 100.0, "100"),
        (0.30000000004, 0.1, "0.3"),
        (1.25, 0.05, "1.25"),
        (-0.0000001, 0.5, "0"),
        (-2.5, 0.5, "-2.5"),
        (0.0625, 0.0625, "0.0625"),
        (0.125, 0.125, "0.125"),
        (0.75, 0.25, "0.75"),
        (1.0, 0.0625, "1"),
        (1.1875, 0.0625, "1.1875"),
    ] {
        assert_eq!(x.tick_label(&units, value, step), crate::tests::regional_text(want), "the tick at {value} of a {step} step");
    }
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
