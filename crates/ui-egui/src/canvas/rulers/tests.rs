#![allow(clippy::unwrap_used)]

use craft::behavior::{CanvasView, Mixed};
use craft::ui::canvas::{Canvas, LABEL_STEP_MIN};
use craft::ui::contract::ShowContainer;
use craft::ui::runtime::env::Env;
use craft::ui::testing::{Fixture, pointer};
use craft_geom::Point;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

use super::{BodyKind, apply, scales, snap_zero, unit_of, units, zero_begin, zero_cancel, zero_commit, zero_update};
use crate::VectorcraftApp;

include!("../../tests/support/canvas/rulers/tests.rs");

/// One pass of the zero-point gesture.
fn zero(app: &mut VectorcraftApp, ctx: &egui::Context, step: impl Fn(&mut VectorcraftApp, &egui::Ui)) {
    ctx.run_ui(Default::default(), |ui| step(app, ui)).textures_delta.clear();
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

/// A guide dragged out of either strip with Shift is made on a tick the strip draws with Video Rulers on, for an artboard
/// away from the document's origin with pixels that are not square, and on the General unit's ticks from the ruler origin
/// with them off.
#[test]
fn shift_drags_a_new_guide_onto_the_ticks_the_video_rulers_draw() {
    for (video, zoom) in [(true, 1.0), (true, 2.6), (false, 2.6)] {
        let mut app = app();
        app.run("artboard.setProps", json!({"index": 0, "x": 37, "y": 53, "videoRulerPixelAspectRatio": 0.9})).unwrap();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        app.run("document.setRulerOrigin", json!({"x": 10, "y": 20, "artboard": 0})).unwrap();
        app.ui.view.video_rulers = video;
        app.view_mut().unwrap().zoom = zoom * f64::from(app.ui_scaling());
        let (x, y, zero) = scales(&app);
        assert_eq!(zero, if video { Point::new(37.0, 53.0) } else { Point::new(10.0, 20.0) });
        let app = Rc::new(RefCell::new(app));
        let (shown_app, area) = (Rc::clone(&app), Rc::new(Cell::new(egui::Rect::NOTHING)));
        let shown_area = Rc::clone(&area);
        let canvas = move |rect: egui::Rect| CanvasView::new(rect, Point::new(150.0, 150.0), zoom);
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shown_app.borrow_mut();
            let rect = ui.available_rect_before_wrap();
            shown_area.set(rect);
            let shown =
                Canvas::new("Document").view(canvas(rect)).rulers(x, y).with_rulers(Some(super::strips(zero, BodyKind::Live))).show(ui, |_, _| {});
            if let Some(out) = shown.output.rulers {
                apply(&mut app, ui, &out, false);
            }
        });
        fixture.room(egui::vec2(500.0, 400.0)).settle();
        fixture.hold(egui::Modifiers::SHIFT);
        let rect = area.get();
        let to = rect.min + egui::vec2(263.0, 217.0);
        for from in [egui::pos2(rect.min.x + 4.0, to.y), egui::pos2(to.x, rect.min.y + 4.0)] {
            fixture.drag_at(from, to - from);
        }
        let released = canvas(rect).to_doc(to);
        let guides = app.borrow().session.active().unwrap().doc.ruler_guides();
        assert_eq!(guides.iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
        for (guide, text, near, zero) in [(&guides[0], x, released.x, zero.x), (&guides[1], y, released.y, zero.y)] {
            let tick = if video {
                text.units.snap_to_tick(guide.pos, zero, zoom, LABEL_STEP_MIN)
            } else {
                zero + Unit::Millimeters.snap_to_ruler_tick(guide.pos - zero, zoom)
            };
            assert!((guide.pos - tick).abs() < 1e-6, "video {video} at {zoom}: {} is not on a tick, {tick} is", guide.pos);
            assert!((guide.pos - near).abs() * zoom < f64::from(LABEL_STEP_MIN), "video {video} at {zoom}: {} by {near}", guide.pos);
        }
    }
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
