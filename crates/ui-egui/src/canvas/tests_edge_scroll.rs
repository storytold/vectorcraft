//! A tool drag held near an edge of the canvas scrolls the view so the drag can go on past what
//! shows (#8551): a Selection tool move carries the art along, a drawing tool's shape grows, and
//! the view stops once the pointer leaves the edge. The Hand tool's drag pans and scrolls no further.

use super::*;
use craft_geom::Point;
use egui::{Pos2, pos2, vec2};
use vectorcraft_engine::Session;

/// One headless canvas frame on an 800 × 600 window.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| show(app, ui));
    out.textures_delta.clear();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// A 400 × 300 document with a 100 pt square at (50, 50), zoomed in to 4× about the square's
/// centre, with `tool` selected; the frame drawn once.
fn zoomed_in(tool: &str) -> (VectorcraftApp, egui::Context, vectorcraft_doc::NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.select_tool(tool);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let v = app.view_mut().unwrap();
    v.zoom = 4.0;
    v.center = Point::new(100.0, 100.0);
    frame(&mut app, &ctx, vec![]);
    (app, ctx, vectorcraft_doc::NodeId(id))
}

fn center(app: &VectorcraftApp) -> Point {
    app.view().unwrap().center
}

/// The issue's case: zoomed in, a selected object dragged towards the panels on the right reaches
/// the canvas's edge. Held there, the view scrolls right and the object goes on with the pointer;
/// back away from the edge, the view stops.
#[test]
fn a_move_held_near_the_right_edge_scrolls_the_view_and_carries_the_art() {
    let (mut app, ctx, id) = zoomed_in("selection");
    let view = app.canvas_view().unwrap();
    let rect = view.rect;
    let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let start = view.to_screen(Point::new(100.0, 100.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(20.0, 0.0))]);
    let edge = pos2(rect.right() - 4.0, start.y);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
    let (c0, x0) = (center(&app), left(&app));
    // Held still at the edge, frame after frame the view scrolls right and the art keeps up.
    let mut last = (c0, x0);
    for _ in 0..5 {
        frame(&mut app, &ctx, vec![]);
        let now = (center(&app), left(&app));
        assert!(now.0.x > last.0.x, "the view scrolls right: {:?} then {:?}", last.0, now.0);
        assert!((now.0.y - c0.y).abs() < 1e-9, "and only right");
        assert!(now.1 > last.1, "the art moves with the pointer: {} then {}", last.1, now.1);
        last = now;
    }
    // The art stays under the pointer: it moved as far as the view (give or take the move's
    // rounding to the pixel grid).
    assert!(((last.1 - x0) - (last.0.x - c0.x)).abs() < 1.0, "art {} view {}", last.1 - x0, last.0.x - c0.x);
    assert!(app.session.active().unwrap().interaction.is_some(), "still the same move");
    // Back away from the edge the view stops.
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(rect.center())]);
    let stopped = center(&app);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(center(&app), stopped, "the view stops away from the edge");
    // The release ends the move where the art is.
    let moved = left(&app);
    frame(&mut app, &ctx, vec![button(rect.center(), false)]);
    let st = app.session.active().unwrap();
    assert!(st.interaction.is_none());
    assert!((left(&app) - moved).abs() < 1e-6);
    assert!(moved > 50.0 + (last.0.x - c0.x), "the art went past where the edge showed at first");
}

/// A drawing tool's drag scrolls too: a rectangle dragged to the bottom edge goes on growing.
#[test]
fn a_rectangle_drag_held_near_the_bottom_edge_keeps_growing() {
    let (mut app, ctx, _) = zoomed_in("rectangle");
    let rect = app.canvas_view().unwrap().rect;
    // Away from the selected square's centre point, where a press moves the square (#5477).
    let start = rect.center() - vec2(150.0, 100.0);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(10.0, 10.0))]);
    // Just past the bottom edge: the canvas scrolls for a drag that goes past its edge.
    let edge = pos2(start.x + 10.0, rect.bottom() + 2.0);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
    let c0 = center(&app);
    // The bottom of the rectangle drawn so far: the preview in the document.
    let preview_bottom = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let mut bottom = f64::MIN;
        st.doc.walk(|n| {
            if let Some(b) = n.geometric_bounds() {
                bottom = bottom.max(b.y1);
            }
        });
        bottom
    };
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![]);
        // Each held frame the preview reaches the pointer in the view as it is now.
        let now = app.canvas_view().unwrap().to_doc(edge).y;
        assert!((preview_bottom(&app) - now).abs() < 0.5, "the preview follows the pointer: {} vs {now}", preview_bottom(&app));
    }
    let c1 = center(&app);
    assert!(c1.y > c0.y && (c1.x - c0.x).abs() < 1e-9, "the view scrolls down: {c0:?} then {c1:?}");
    let bottom = app.canvas_view().unwrap().to_doc(edge).y;
    frame(&mut app, &ctx, vec![button(edge, false)]);
    let st = app.session.active().unwrap();
    let made = st.selection.objects.first().and_then(|id| st.doc.node(*id)).and_then(|n| n.geometric_bounds()).unwrap();
    assert!((made.y1 - bottom).abs() < 0.5, "the rectangle reaches the pointer in the scrolled view: {} vs {bottom}", made.y1);
}

/// A drag held at the edge scrolls to art left of the first artboard and stops at that art's edge.
#[test]
fn a_drag_held_near_the_left_edge_scrolls_to_art_left_of_the_artboard() {
    let (mut app, ctx, _) = zoomed_in("selection");
    app.session.execute("shape.rectangle", &json!({"x": -300, "y": 50, "width": 100, "height": 100})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    // The first artboard's left edge is already in view; the art is left of what shows.
    app.view_mut().unwrap().center = Point::new(0.0, 200.0);
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let left = |app: &VectorcraftApp| app.canvas_view().unwrap().visible().x0;
    let before = left(&app);
    assert!(before > -200.0 && before < 0.0, "the artboard's edge shows and the art does not: {before}");
    let start = view.rect.center();
    let edge = pos2(view.rect.left() - 40.0, start.y);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start - vec2(20.0, 0.0))]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
    for _ in 0..400 {
        frame(&mut app, &ctx, vec![]);
    }
    let after = left(&app);
    assert!((after + 300.0).abs() < 1.0, "the view stops at the art's left edge: {before} then {after}");
    frame(&mut app, &ctx, vec![button(edge, false)]);
}

/// At the highest zoom a slow drag on a 240 Hz display asks for under a thousandth of a document point a frame. The
/// view scrolls by all of those steps together.
#[test]
fn a_slow_drag_at_the_highest_zoom_scrolls_the_view() {
    let (mut app, ctx, _) = zoomed_in("rectangle");
    app.session.execute("select.none", &json!({})).unwrap();
    app.view_mut().unwrap().zoom = vectorcraft_engine::WindowView::ZOOM_RANGE.1;
    frame(&mut app, &ctx, vec![]);
    let rect = app.canvas_view().unwrap().rect;
    let start = rect.center();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(20.0, 0.0))]);
    // A point inside the 32-point band along the canvas's edge, where the scroll is slowest.
    let edge = pos2(rect.right() - 31.0, start.y);
    let held = |app: &mut VectorcraftApp, events| {
        let time = Some(ctx.input(|i| i.time) + 1.0 / 240.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, time, events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
        center(app)
    };
    let before = held(&mut app, vec![egui::Event::PointerMoved(edge)]);
    let mut after = before;
    for _ in 0..24 {
        after = held(&mut app, vec![]);
    }
    // These 24 frames last a tenth of a second. The view shows the steps to the nearest pixel.
    let moved = (after.x - before.x) * app.view().unwrap().zoom;
    let slowest = f64::from(craft::ui::canvas::Autoscroll::MIN_SPEED) / 10.0;
    assert!(moved >= slowest - 1.0, "the view scrolls right by {moved} points, at least {slowest}");
    assert_eq!(after.y, before.y, "and only right");
    held(&mut app, vec![button(edge, false)]);
}

/// The Hand tool's own drag is not a tool drag: held near the edge it pans with the pointer only.
#[test]
fn a_hand_drag_held_near_the_edge_does_not_scroll_on() {
    let (mut app, ctx, _) = zoomed_in("hand");
    let rect = app.canvas_view().unwrap().rect;
    let start = rect.center();
    let before = center(&app);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let edge = pos2(rect.right() - 4.0, start.y);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
    let c0 = center(&app);
    assert!(c0.x < before.x, "dragging the selected Hand right must pan the view");
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(center(&app), c0);
    frame(&mut app, &ctx, vec![button(edge, false)]);
}

#[test]
fn a_freehand_stroke_at_the_edge_keeps_the_artwork_stationary() {
    let (mut app, ctx, original) = zoomed_in("pencil");
    let rect = app.canvas_view().unwrap().rect;
    let start = rect.center() - vec2(120.0, 60.0);
    let edge = pos2(rect.right() - 2.0, start.y + 40.0);
    let initial = center(&app);
    let nodes = |app: &VectorcraftApp| {
        let mut count = 0;
        app.session.active().unwrap().doc.walk(|_| count += 1);
        count
    };
    let before = nodes(&app);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(15.0, 25.0))]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
    for _ in 0..5 {
        frame(&mut app, &ctx, vec![]);
        assert_eq!(center(&app), initial);
    }
    frame(&mut app, &ctx, vec![button(edge, false)]);
    assert!(nodes(&app) > before, "the pencil drew a new path");
    assert!(app.session.active().unwrap().doc.node(original).is_some());
}

#[test]
fn selected_zoom_tool_clicks_option_clicks_and_drags_a_marquee() {
    let (mut app, ctx, _) = zoomed_in("zoom");
    app.session.prefs.animated_zoom = false;
    let rect = app.canvas_view().unwrap().rect;
    let position = rect.center();
    let zoom = |app: &VectorcraftApp| app.view().unwrap().zoom;
    let initial = zoom(&app);
    for pressed in [true, false] {
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(position), button(position, pressed)]);
    }
    let enlarged = zoom(&app);
    assert!(enlarged > initial, "click should zoom in: {initial} -> {enlarged}");
    let modifiers = egui::Modifiers::ALT;
    for pressed in [true, false] {
        let event = egui::Event::PointerButton { pos: position, button: egui::PointerButton::Primary, pressed, modifiers };
        frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(modifiers), event]);
    }
    frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    let reduced = zoom(&app);
    assert!(reduced < enlarged, "Option-click should zoom out: {enlarged} -> {reduced}");
    let start = position - vec2(90.0, 65.0);
    let end = position + vec2(80.0, 55.0);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    frame(&mut app, &ctx, vec![button(end, false)]);
    assert!(zoom(&app) > reduced, "the marquee should fit its region to the view");
}
