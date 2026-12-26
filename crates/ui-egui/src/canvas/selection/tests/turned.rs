//! The selection's box on the canvas and in the panels around a key its blend turns: both show and
//! edit the key where the canvas draws it. The bar of [`turned_bar`], stored at (220, 240)–(280, 260),
//! is drawn at (240, 220)–(260, 280).

use craft_geom::Rect;
use egui::{Event, Key, Modifiers};

use super::*;
use crate::tests::panel_harness::Panel;

const DRAWN: Rect = Rect::new(240.0, 220.0, 260.0, 280.0);

fn drawn_bounds(app: &VectorcraftApp, id: NodeId) -> Rect {
    drawn_object(&app.session.active().unwrap().doc, id).unwrap().geometric_bounds().unwrap()
}

#[track_caller]
fn assert_box(at: Rect, want: Rect, why: &str) {
    assert!(is_box(at, want), "{why}: {at:?}, not {want:?}");
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The bounding box, the box of the panels' fields and the selection's outline box go round the
/// drawn art, for the key alone, with a plain object, for the whole blend, and for the blend and its
/// key; with anchors selected, round those as drawn, also with the blend selected.
#[test]
fn the_boxes_of_a_turned_blend_key_go_round_it_where_it_is_drawn() {
    let (mut app, curve) = canvas_app();
    let (blend, bar) = turned_bar(&mut app);
    let plain = app.session.active().unwrap().doc.node(curve).unwrap().geometric_bounds().unwrap();
    for (ids, want, why) in [
        (vec![bar], DRAWN, "a key alone"),
        (vec![bar, curve], DRAWN.union(plain), "a key and a plain object"),
        (vec![blend], DRAWN.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the whole blend"),
        (vec![blend, bar], DRAWN.union(Rect::new(40.0, 40.0, 60.0, 60.0)), "the blend and its key"),
    ] {
        app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        let bx = app.selection_box().unwrap();
        assert_box(bx.to_doc().transform_rect_bbox(bx.rect), want, why);
        assert_box(app.selection_page_box().unwrap().rect, want, why);
        // The visual bounds add the half point of the 1 pt stroke.
        let visual = app.selection_bounds().unwrap();
        assert!(visual.contains_rect(want) && !visual.contains_rect(want.inset(5.0)), "{why}: {visual:?}");
    }
    app.run("select.anchorsMany", json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": "set"})).unwrap();
    assert_box(app.selection_box().unwrap().rect, Rect::new(240.0, 280.0, 260.0, 280.0), "the drawn bottom edge");
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("select.anchorsMany", json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": "add"})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [blend, bar]);
    assert_box(app.selection_box().unwrap().rect, Rect::new(40.0, 40.0, 260.0, 280.0), "the blend and the drawn bottom edge");
}

/// The middle handle of the drawn bottom edge, dragged down with the Selection tool, stretches the
/// key as drawn, live and after the release, in one undo step.
#[test]
fn a_handle_of_a_turned_blend_keys_box_stretches_it_where_it_is_drawn() {
    let (mut app, _) = canvas_app();
    let (_, bar) = turned_bar(&mut app);
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    (app.ui.view.smart_guides, app.ui.view.snap_to_point) = (false, false);
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let (from, to) = (view.to_screen(Point::new(250.0, 280.0)), view.to_screen(Point::new(250.0, 310.0)));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let before = app.session.active().unwrap().doc.node(bar).unwrap().clone();
    let steps = undo_steps(&app);
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(from)]);
    canvas_frame(&mut app, &ctx, vec![button(from, true)]);
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(from + (to - from) * 0.5)]);
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
    let want = Rect::new(240.0, 220.0, 260.0, 310.0);
    assert_box(drawn_bounds(&app, bar), want, "during the drag");
    canvas_frame(&mut app, &ctx, vec![button(to, false)]);
    canvas_frame(&mut app, &ctx, vec![]);
    assert_box(drawn_bounds(&app, bar), want, "after the release");
    assert_box(app.selection_page_box().unwrap().rect, want, "the box");
    assert_eq!(undo_steps(&app), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(*app.session.active().unwrap().doc.node(bar).unwrap(), before, "one undo step");
}

/// The Transform panel shows the drawn width and Y of the key, and a typed width gives it that
/// width as drawn.
#[test]
fn the_transform_panel_sizes_a_turned_blend_key_as_it_is_drawn() {
    use craft::ui::contract::Role;
    let (mut app, _) = canvas_app();
    let (_, bar) = turned_bar(&mut app);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    app.ui.transform_panel.reference_point = 4;
    let steps = undo_steps(&app);
    let mut p = Panel::new(app, crate::panels::transform::show);
    assert_eq!(p.value("Width"), Some(vectorcraft_doc::Unit::Points.format(20.0)));
    assert_eq!(p.value("Height"), Some(vectorcraft_doc::Unit::Points.format(60.0)));
    p.click_role("Width", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("50");
    p.key(Key::Enter, Modifiers::NONE);
    p.frame();
    let app = p.app();
    assert_box(drawn_bounds(&app, bar), Rect::new(225.0, 220.0, 275.0, 280.0), "50 pt wide about its center");
    assert_eq!(undo_steps(&app), steps + 1);
}

/// The arrow keys and the Unit Converter's Apply edit the key as drawn, and Rotate View to
/// Selection turns the view to the angle of the drawn box.
#[test]
fn the_other_edits_by_the_box_go_by_the_drawn_key() {
    let (mut app, _) = canvas_app();
    let (_, bar) = turned_bar(&mut app);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    let mods = craft::keymap::Mods::from_egui(&Modifiers::SHIFT, crate::keymap::platform());
    crate::shortcuts::nudge(&mut app, egui::vec2(0.0, 1.0), mods, false);
    assert_box(drawn_bounds(&app, bar), DRAWN + craft_geom::Vec2::new(0.0, 10.0), "ten increments down");
    app.run("edit.undo", json!({})).unwrap();

    app.ui.transform_panel.reference_point = 4;
    app.session.prefs.constrain_proportions = false;
    let width = crate::addons::units::Converter { points: Some(50.0), ..Default::default() };
    crate::addons::units::apply(&mut app, &width).unwrap();
    assert_box(drawn_bounds(&app, bar), Rect::new(225.0, 220.0, 275.0, 280.0), "50 pt wide");
    app.run("edit.undo", json!({})).unwrap();

    let turn = app.run("view.rotateToSelection", json!({})).unwrap()["angle"].as_f64().unwrap();
    assert!((turn.abs() - 90.0).abs() < 1e-6, "the drawn box is a quarter turn round: {turn}");
}

/// Rotate View to Selection turns the view to the angle of the box the canvas draws: that of the
/// blend with the blend and its key selected, also when the key has an angle of its own, and none
/// with anchors selected, whose box is square to the page.
#[test]
fn rotate_view_to_selection_goes_by_the_box_of_a_blend_with_its_key() {
    let (mut app, _) = canvas_app();
    let (blend, bar) = turned_bar(&mut app);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    app.run("object.rotateBoundingBox", json!({"angle": 15})).unwrap();
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    app.run("select.set", json!({"ids": [blend.0, bar.0]})).unwrap();
    let to_selection = |app: &mut VectorcraftApp| {
        let turn = app.run("view.rotateToSelection", json!({})).unwrap()["angle"].as_f64().unwrap();
        assert_eq!(app.view().unwrap().rotation, turn);
        turn
    };
    let (turn, boxed) = (to_selection(&mut app), app.selection_box().unwrap().angle);
    assert!((turn - 30.0).abs() < 1e-6 && (turn - boxed).abs() < 1e-6, "the view at {turn}, the box at {boxed}");

    let pick = |mode: &str| json!({"items": [{"id": bar.0, "anchors": [[0, 1], [0, 2]]}], "mode": mode});
    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    app.run("select.anchorsMany", pick("add")).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, [blend, bar]);
    assert_eq!((to_selection(&mut app), app.selection_box().unwrap().angle), (0.0, 0.0), "the blend and anchors of its key");
    app.run("select.anchorsMany", pick("set")).unwrap();
    assert_eq!((to_selection(&mut app), app.selection_box().unwrap().angle), (0.0, 0.0), "anchors of the key alone");
}
